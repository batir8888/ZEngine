---
name: zengine-graphics
description: Графика и рендер ZEngine: PBR, освещение (каскадные тени, PCSS, HDR GGX-зонды отражений, GI ProbeVolume/lightmaps/autoLighting), Reversed-Z, постобработка (AgX/ACES Fitted, 6-уровневый bloom с Karis, SSAO, SSR, SSRTGI, contact shadows, FastTAA/TAA/SMAA/FXAA), HLSL-шейдеры, Shader Graph, VFX Graph, ComputeShader/AsyncGPUReadback, трассировка лучей, FSR 1/3.1, стриминг мипов, режимы экрана и Light2D.
---

# Графика и рендер в ZEngine

Единый прямой кластерный forward-пайплайн поверх собственных бэкендов: D3D12 и Vulkan на Windows, Vulkan на Linux, WebGPU и WebGL 2 в браузере (`renderer/own`). Буфер глубины — Reversed-Z, рабочее пространство освещения — линейное HDR (`Rgba16Float`), лицевые грани по часовой стрелке.

## Освещение, окружение и туман

- Источники: `Directional`, `Point`, `Spot` (с `innerSpotAngle`), запекаемые области `Rectangle` и `Disc`. Режим `lightmapBakeType`: `Realtime`, `Mixed`, `Baked`.
- Тени: 1–4 каскада 2048² для направленного света; до 64 срезов 1024² для `Spot`/`Point`; мягкие тени PCSS (`shadowRadius`, `shadowAngle`).
- Автоматическое освещение (`autoLighting` в `ProjectSettings.json`, включено по умолчанию): атмосфера, непрямой свет от мировых каскадов излучения на GPU, экранные отражения половинного разрешения, автоэкспозиция.
- Запекание (`ProbeVolume` + lightmaps для `Contribute GI`): окно Lighting или `zengine lighting bake Assets/Scenes/Main.scene --samples 2048 --json` (при закрытом редакторе).
- Зонды отражений (`ReflectionProbe`): HDR `RGBA16F` кубические карты с бесшовной префильтрацией GGX по мипам. Поддерживается импорт `.hdr` текстур.
- Туман сцены: `fogMode` `0` (выкл), `1` (Linear), `2` (Exponential squared), `3` (Exponential height + aerial perspective: `fogHeightFalloff`, `fogBaseHeight`, `fogScatterIntensity`, `fogScatterExponent`).

## Постобработка, сглаживание и апскейл

- `PostProcess` на камере и глобальные/локальные `Volume` (`blendDistance`, приоритет, вес):
  - Тонмаппинг: `AgX` (по умолчанию), `ACES Fitted`, `Reinhard`, `None`.
  - 6-уровневая пирамида bloom с подавлением firefly (Karis), цветокоррекция, виньетка, DoF, motion blur, `lens_distortion`, хроматическая аберрация, зерно.
  - `SSAO`, `SSR` (с размытием), `SSRTGI` (Low…Extreme/Custom), экранные контактные тени (`contact_shadows`, `contact_shadow_length`, `contact_shadow_strength`).
- Сглаживание (`Camera.antiAliasing` / `QualitySettings.antiAliasing`): `Default` (Auto), `Off`, `FXAA`, `SMAA` (с диагоналями и защитой мелкой шахматки), `FastTAA` (однопроходное), `TAA` (FSR 3.1 при scale 1). MSAA нет.
- Апскейл: `Off`, `Bilinear`, `FSR 1` (EASU + RCAS), `AMD FSR 3.1.6` (D3D12, Vulkan, WebGPU; на WebGL 2 — FSR 1).
- Экран и курсор из C#: `Screen.fullScreenMode` (`FullScreenMode`), `Screen.currentResolution`, `Screen.resolutions`, `Screen.SetResolution(w, h, mode, refreshRate)`, `Cursor.lockState`, `Cursor.visible`.

## Шейдеры, Shader Graph, VFX и Compute

- `.shader` (форма ShaderLab + HLSL): `Properties`, `Cull`, `ZWrite`, `ZTest`, `Blend`, `ColorMask`, `Offset`, `Queue`, `Stencil`, `Pass`, `UsePass`, `GrabPass`, `HLSLINCLUDE`, `#include "ZEngine.hlsl"`, `#pragma multi_compile` / `shader_feature` / `multi_compile_instancing`.
- Функции `ZEngine.hlsl`: `ZEngineObjectToClip`, `ZEnginePBR`, `ZEngineApplyFog`, `ZEngineDetailMask`, `ZEngineApplyDetailAlbedo`, `ZEngineApplyDetailNormal`, `ZENGINE_LIGHTMAP_*`, `ZE_SAMPLE_VT` (виртуальные текстуры `[VirtualTexture]`).
- Из C#: `MaterialPropertyBlock`, `Shader.EnableKeyword`, `Shader.SetGlobalFloat/Int/Vector/Color/Texture`, `Shader.ClearGlobalTexture`, `Shader.PropertyToID`, `Mesh.UploadMeshData`/`Apply`/`Release` и `uv2`.
- `ComputeShader` / `ComputeBuffer` (HLSL `#pragma kernel`) и inline ray tracing (`RayTracingAccelerationStructure`, `RayTracingShader` `.raytrace` на DX12/Vulkan, проверка `SystemInfo.supportsInlineRayTracing`). В веб-сборках синхронный `ComputeBuffer.GetData` бросает исключение — используй `AsyncGPUReadback`.
- Графы: `.shadergraph` / `.shadersubgraph` (Lit/Unlit, ~60 узлов, Custom Function) и `.vfx` (GPU-частицы).
- Стриминг мипов: флаг в `.meta` + `QualitySettings.streamingMipmapsActive/MemoryBudget/MaxLevelReduction`.

## Проверка и отладка

1. `zengine -p $project shader check --json` или `zengine shader compile Assets/Shaders/Foo.shader --json`.
2. `zengine -p $project run --headless --frames 60 --screenshot "$project/Temp/render.png" --json`.
3. `zengine -p $project profile capture/trace/memory/rdoc-capture [--game] --json`.
4. В редакторе: **Frame Debugger**, **Profiler → GPU / Shaders**, **Scene View** режимы (Lighting Only, Normals, UV Checker, Overdraw, Mipmaps).
5. На WebGL 2 нет compute, теней, пробников отражений, SSRTGI, GPU occlusion culling и VFX Graph — учитывай это при проектировании веб-игр.
6. Подробности: `docs/ARCHITECTURE.md`, `docs/COVERAGE.md` (раздел 4.8) и `docs/SCRIPTING.md`.
