# Набор скиллов ZEngine

Готовые скиллы для ИИ-агентов (Codex, Claude Code, Antigravity и совместимых инструментов). В каждой папке лежат `SKILL.md` (с YAML-заголовком `name`/`description`) и `agents/openai.yaml`.

| Скилл | Область |
|---|---|
| [zengine-cli](zengine-cli/SKILL.md) | CLI `zengine`, сцены/префабы/ассеты, `scripts compile/eval`, `[CliCommand]`, живой редактор, `--game`, `profile *` и мультиагентная координация (`agent`, `lease`, `scene batch/shard`) |
| [zengine-scripting](zengine-scripting/SKILL.md) | C# 15 / .NET 11, жизненный цикл, сериализация, атрибуты Inspector, `ScriptableObject`, Jobs/Collections/Burst, `ZEngine.Entities` (`zengine-ecs`), `ZEngine.Profiling`, `ZEngineEditor` |
| [zengine-graphics](zengine-graphics/SKILL.md) | Forward PBR, Reversed-Z, HDR GGX-зонды, GI, высотный туман, `PostProcess`/`Volume` (`AgX`/`ACES Fitted`, bloom pyramid, `FastTAA`/TAA/SMAA/FXAA), HLSL, Shader/VFX Graph, Compute/RT, FSR 1/3.1 |
| [zengine-physics](zengine-physics/SKILL.md) | Rapier 3D и 2D, коллайдеры, суставы, `CharacterController`, запросы, слои, эффекторы 2D, `Cloth` и Physics Debugger |
| [zengine-ui](zengine-ui/SKILL.md) | UI Toolkit (`ZEngine.UIElements`, `.uxml`/`.uss`, Flexbox, UI Builder/Debugger), Canvas-UI (`ZEngine.UI`, включая `Dropdown` и 9-slice) и UI редактора |
| [zengine-animation](zengine-animation/SKILL.md) | `.anim`, `Animator` (слои, blend trees, события), `SkinnedMeshRenderer` (морфы, субмеши, деформеры), `Playables` и `Timeline` |
| [zengine-audio](zengine-audio/SKILL.md) | `AudioSource`/`AudioListener`, 2D/3D-звук, эффект Доплера, `AudioReverbZone`, `AudioMixer` (группы, эффекты, снапшоты) |
| [zengine-world](zengine-world/SKILL.md) | `Terrain` (4-слойный PBR-сплатмап, geomipmaps, сшивка границ), `FoliageInstancer`, `WorldStreamer`, `NavMesh` (3D/2D), `Tilemap` и `Light2D` |
| [zengine-build](zengine-build/SKILL.md) | Build Profiles, кросс-сборки Windows/Linux, CoreCLR/NativeAOT, Dedicated Server, Web/WebGPU/WebGL 2 (`ILLink`, KTX2), пакеты, хуки сборки, тесты и бенчмарки |
| [zengine-modeling](zengine-modeling/SKILL.md) | Полная документация и скилл по моделированию `.zmodel`: примитивы, скульптинг, кривые, процедурная генерация, ретопология, выкройки, волосы, риг, покраска/кисти/стек материалов, сборки, подгонка по референсам, проверка, история, упаковка/оптимизация и GLB |

Чтобы установить базовую встроенную инструкцию по CLI в любой проект игры, используйте `zengine skill install` (`.claude/skills/zengine/SKILL.md` или раздел `AGENTS.md`).
