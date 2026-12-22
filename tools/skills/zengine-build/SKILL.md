---
name: zengine-build
description: Сборка, упаковка, пакеты, тестирование, бенчмарки и профайлинг игр в ZEngine: Build Profiles, кросс-сборка Windows/Linux, CoreCLR и NativeAOT (rd.xml), Dedicated Server, веб-сборки (WebGPU/WebGL 2, Basis/KTX2, ILLink-обрезка, link.xml), профили dist/dist-thin (panic=abort), Packages/manifest.json, хуки ZEngine.Build, тесты ZEngine.Testing, bench и profile.
---

# Сборка, тесты и производительность в ZEngine

## Build Profiles и цели

- Окно **File → Build Profiles...** (`Ctrl+Shift+B`) или `zengine build [--profile NAME] [--out DIR] [--development] [--target windows|linux|web] [--backend coreclr|aot] [--server]`.
- Справочные команды: `zengine build profiles`, `zengine build targets`, `zengine build report`.
- Бэкенды скриптов:
  - **CoreCLR** (JIT + `dotnet/`): кросс-сборка на Windows и Linux (другая ОС берётся из `players/<rid>/` редактора; Linux-сборка с Windows упаковывается в `.tar.gz`, чтобы сохранить бит исполнения).
  - **NativeAOT** (`GameAssembly.dll`/`.so`): только под ОС редактора, без рантайма .NET; редактор сам пишет `Library/AotBuild/GameAssembly.csproj` и `rd.xml` для generic-полей скриптов.
  - **Mono (browser-wasm)** для Web: 1 поток (`players/web/`) или многопоточный (`players/web-mt/`).
- **Dedicated Server** (`--server`): `boot.json`, без окна, рендера, звука, текстур и шрифтов; в скриптах `ZENGINE_SERVER` и `Application.isBatchMode`.
- Профили Rust: `dist` (fat LTO, `strip = "symbols"`, `panic = "abort"`) и `dist-thin` (thin LTO для быстрой пробы).

## Веб-сборки (WebGPU / WebGL 2)

- Игры пакуются в `game.pak` + `.wasm.z` (deflate), страница распаковывает через `DecompressionStream` и кэширует в Cache API под хэшем сборки.
- Скрипты и framework-сборки в `_framework/` автоматически обрезаются по членам через `ILLink` (`coreAssembly` остаётся `copy` для сохранения токенов icall; пользовательские исключения — `Assets/link.xml`). При отсутствии инструментов или `ZENGINE_WEB_IL_TRIM=0` идёт откат на обрезку по графу сборок.
- Текстуры (`Compression: Normal`) перекодируются в Basis Universal ETC1S (KTX2, кэш в `Library/BuildTextures`).
- Запускать только по HTTP (не `file://`). В браузере нет `ComputeBuffer.GetData` (используй `AsyncGPUReadback`), нет HTTP-запросов, геймпадов и буфера обмена.

## Пакеты и хуки сборки

- `Packages/manifest.json` и `packages-lock.json`: `zengine package list/add/remove/resolve` (поддерживаются `file:`, архивы `.zip`/`.tgz`, Git URL, scoped-реестры `--registry`).
- Хуки `ZEngine.Build`: `IPreprocessBuildWithReport`, `IPostprocessBuildWithReport` (`callbackOrder`), остановка сборки через `BuildFailedException`.
- Скрипты выпуска: `scripts/build-release.cmd`, `scripts/build-fast.cmd`, `scripts/build-linux.sh`, `scripts/player-windows.cmd`, `scripts/player-linux.cmd`, `scripts/player-web.cmd`.

## Тесты, бенчмарки и профайлинг

```powershell
zengine -p $project test list --platform all --json
zengine -p $project test run --platform all --results "$project/TestResults/all.xml" --json
zengine -p $project bench run --scene Assets/Scenes/Main.scene --out "$project/Temp/bench-new" --json
zengine bench compare "$project/Temp/bench-base" "$project/Temp/bench-new" --threshold 5 --fail-on-worse --json
zengine -p $project profile recording --out "$project/Temp/new.zprof.json" --json
zengine profile compare "$project/Temp/base.zprof.json" "$project/Temp/new.zprof.json" --json
```

- `ZEngine.Testing`: `[Test]`, `[TestCase]`, `[TestCaseSource]`, `[ZEngineTest]` (корутины и кадры), `async Task`, `Assert`, `LogAssert`, `Measure`; NUnit 3 XML.
- Единый скрипт проверок движка: `scripts/check.cmd` (`-Fast`, `-Vulkan`, `-Wasm`, `-Linux`, `-All`, `-Strict`).
- Подробности: `docs/BUILD.md` и `tools/apidocs/guides/Guide-Build.md`.
