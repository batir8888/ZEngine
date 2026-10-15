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
| `prism-platform` | Os, Platform, PlatformSDL, DirectoryWatcher, Crash, Jobs, Profiler, Http | |
| `prism-scene` | Scene, Components, SceneSerializer, Prefab, Primitives, Picking | |
| `prism-assets` | Assets, ImageIO, Model, Font, Packages, ProjectLock, ProjectVersion, Vcs | |
| `prism-render` | Renderer, Shader, ShaderGraph (wgpu) | |
| `prism-physics` | Physics, Physics2D | |
| `prism-anim` | Animation | |
| `prism-audio` | Audio (miniaudio -> cpal) | |
| `prism-nav` | Navigation | |
| `prism-tilemap` | Tilemap | |
| `prism-ui` | UI, UIDocument, UITK* (UXML/USS) | |
| `prism-script` | ManagedRuntime, ScriptBridge, ScriptSystem, ScriptSolution, ScriptTemplates (hostfxr) | |
| `prism-engine` | Engine, TestSession, Bench | |
| `prism-player` | player/ | |
| `prism-editor` | editor/ | |

Order follows the dependency graph: platform and scene next, then assets, render, the gameplay
systems, scripting, and finally the player and the editor.
