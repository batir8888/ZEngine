<img src="assets/branding/zengine-logo.svg" alt="ZEngine" width="96" align="right">

# ZEngine

Редактор и рантайм интерактивных 3D- и 2D-приложений с API скриптов в духе Unity. Движок, редактор и плеер написаны
на Rust, игровой код пишется на C# 15 и .NET 11.

![Редактор ZEngine: сцена из шаблона проекта, у сферы открыт Inspector со скриптом Bobbing](docs/images/editor.png)

**Разделы:** [возможности](#возможности) · [быстрый старт](#быстрый-старт) · [пример скрипта](#пример-скрипта) ·
[командная строка](#командная-строка) · [платформы](#платформы) · [документация](#документация) ·
[онлайн-вики C# API](https://gitflic.ru/project/batir2006/zengine/wiki) ·
[структура репозитория](#структура-репозитория) · [лицензия](#лицензия)

> **Статус.** ZEngine реализуется по функциональному [ТЗ](docs/TZ.md) и покрывает ключевые подсистемы, но это не
> полный клон Unity: `using UnityEngine;` не компилируется, совпадает только часть API. Что реализовано, а чего нет,
> сказано в [матрице покрытия](docs/COVERAGE.md) и [перечне пробелов API](docs/API_GAP.md). Облачных сервисов, учётных
> записей и телеметрии в проекте нет.

## Возможности

### Редактор

* Докинг-окна: Hierarchy, Scene, Game, Inspector, Project, Console, Animation, Animator, Profiler, Lighting,
  Frame Debugger, Package Manager, UI Builder и другие; своя тема, раскладки и горячие клавиши.
* Гизмо и привязки, выделение кликом и рамкой, скрытие и запрет выбора объектов в Scene view, undo/redo.
* Play/Pause/Step с откатом изменений при выходе, горячая перезагрузка скриптов.
* Сцены и префабы в детерминированном текстовом JSON, удобном для VCS; вложенные префабы, варианты, переопределения.
* Свои окна, инспекторы, меню и инструменты на C# в пространстве `ZEngineEditor`.
* [Моделирование через CLI и C#](tools/skills/zengine-modeling/SKILL.md) с построением по сечениям, объёмам и процедурному графу, лепкой, стеком слоёв материалов, покраской, автоупаковкой/оптимизацией (`model pack`/`optimize`), экспортом GLB и живой синхронизацией `.zmodel` со сценой редактора. Подробности: [форма и генерация](tools/skills/zengine-modeling/references/shape.md), [персонажи и костюмы](tools/skills/zengine-modeling/references/character.md), [проверка и история](tools/skills/zengine-modeling/references/review.md).
* Профайлер (`CPU`/`Timeline`/`GPU`/`GC`/`Stats`/`Compare`/`Audit`/`Shaders`, экспорт `.zprof.json` и Chrome Trace, RenderDoc API), Memory Profiler, Frame Debugger, Physics Debugger, Test Runner.

### Графика

* Один прямой (forward) пайплайн для всех проектов: PBR (металлик/шероховатость, GGX), линейное освещение, HDR.
* Готовый свет без настройки: атмосфера, непрямой свет от зондов в реальном времени, отражения по экрану,
  автоэкспозиция (настройка проекта `autoLighting`).
* Направленный, точечный и прожекторный свет, каскадные тени, HDR-зонды отражений (`RGBA16F`, префильтрация GGX), запекание lightmap на GPU или CPU, экспоненциальный высотный туман с aerial perspective, Reversed-Z буфер глубины.
* Постобработка через объёмы (AgX по умолчанию, ACES Fitted и Reinhard, 6-уровневая пирамида bloom с подавлением Karis, SSAO, SSR с размытием, экранные контактные тени, specular AA, TAA/`FastTAA`/SMAA/FXAA, зерно плёнки и др.), временной апскейл AMD FSR 3.1 и пространственный FSR 1, LOD-группы, стриминг мипов, detail-карты.
* GPU-морфинг (блендшейпы), многоматериальные скелетные меши, шейдеры на HLSL и Shader Graph, GPU-частицы VFX Graph и CPU-система частиц.
* 2D: спрайты, тайлмапы, слои сортировки, свет `Light2D`.

### Игровые системы

* **Физика:** Rapier 3D и 2D (со слоями и масками коллайдеров), запросы, суставы, контроллер персонажа, симуляция ткани (`Cloth`).
* **Анимация:** клипы, Animator, Playables, Timeline, скелетная анимация и блендшейпы из glTF и FBX.
* **UI:** Canvas, собственный UI Toolkit (UXML/USS), IMGUI для инструментов редактора.
* **Звук:** 2D и 3D, микшер с эффектами и снапшотами, зоны реверберации.
* **Мир:** Terrain (4-слойный PBR-сплатмап, процедурный anti-tiling, смешивание по наклону и высоте, geomipmap LOD со сшивкой границ), инстансинг растительности (`FoliageInstancer`), потоковая подгрузка чанков (`WorldStreamer`), навигация NavMesh.
* **Ввод:** Input System с картами действий и классический `Input`, геймпады, сенсорный экран.

### Скрипты на C#

* C# 15 на .NET 11 / CoreCLR, компиляция Roslyn прямо в редакторе, сборки `.asmdef`.
* `MonoBehaviour`, корутины, события столкновений, сериализуемые поля и атрибуты Inspector, `ScriptableObject`.
* Математика в стиле Unity.Mathematics (`float3`, `quaternion`, `math`), задачи Jobs, Native-коллекции, Burst и нативное Rust-ядро ECS (`zengine-ecs`, 16 КБ SoA-чанки и двусторонний мост `GameObject ↔ Entity`) с C#-фасадом `ZEngine.Entities`, API профилирования `ZEngine.Profiling`.
* Тесты: `[Test]`, `[TestCase]`, `[ZEngineTest]`, запуск из окна или командной строки с отчётом NUnit XML.

### Ассеты и сборка

* GUID в `.meta`, кэш импорта, текстуры, модели OBJ/glTF/FBX, звук, шрифты TTF, импортёры на C#, пакеты `Packages/manifest.json`.
* Build Settings собирает автономную папку игры с рантаймом .NET: игрокам его ставить не нужно.
* [Мультиплеер](docs/MULTIPLAYER.md) с отдельной компиляцией клиента и сервера, репликацией ECS, RPC, предсказанием ввода и коррекцией движения. В [примере Arena](tools/samples/Multiplayer/Assets) можно подключить до восьми игроков.
* Скрипты в сборке работают на CoreCLR или NativeAOT; есть выделенный сервер и веб-сборки с обрезкой сборок по членам через `ILLink` (`panic=abort` в `dist`-профилях плеера).

## Быстрый старт

Нужны Windows 10/11 x64 с GPU Direct3D 12, [Rust](https://rustup.rs) 1.101.0 (версию задаёт [rust-toolchain.toml](rust-toolchain.toml)),
.NET 11 SDK и интернет при первой сборке.

```bat
powershell -ExecutionPolicy Bypass -File scripts\fetch-dxc.ps1
scripts\build-release.cmd
dist\zengine-editor.exe
```

Первый скрипт кладёт компилятор шейдеров DXC в `rust\.dxc`, второй собирает переносимую папку `dist\` с редактором,
плеером и CLI. На стартовом экране редактора можно создать или открыть проект. Сборка на Linux, профили cargo,
ручная сборка управляемого слоя, тесты и бенчмарки описаны в [docs/BUILD.md](docs/BUILD.md).

```bat
zengine-editor.exe --project C:\Games\MyGame        rem открыть проект
zengine-editor.exe --create-project C:\Games\New    rem создать проект из шаблона (без окна)
zengine-editor.exe --project C:\Games\MyGame --build C:\Games\MyGame\Build\Win64   rem собрать плеер (CI)
zengine-player.exe --project C:\Games\MyGame        rem запустить проект без редактора
```

| Клавиши | Действие |
|---|---|
| `Q` `W` `E` `R` | инструменты |
| `F` | перейти к выделенному |
| `H` | скрыть или показать выделенное в Scene view |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo |
| `Ctrl+D`, `Del` | дублировать, удалить |
| `Ctrl+S` | сохранить |
| `Ctrl+P` | Play |
| `Ctrl+клик`, `Shift+клик` | множественное выделение |
| ПКМ + `WASD`/`QE` | полёт камеры сцены |
| СКМ, `Alt`+ЛКМ, колесо | панорама, орбита, приближение |

## Пример скрипта

Этот скрипт есть в шаблоне нового проекта. Поля появляются в Inspector, изменения подхватываются без перезапуска.

```csharp
using ZEngine;

// Moves the object up and down on a sine wave.
public class Bobbing : MonoBehaviour
{
    [Range(0f, 3f)] public float amplitude = 0.5f;
    public float speed = 2f;

    float3 start;

    void Start()
    {
        start = transform.position;
        Debug.Log($"{gameObject.name} bobbing from {start}");
    }

    void Update()
    {
        transform.position = start + math.up() * (math.sin(Time.time * speed) * amplitude);
    }
}
```

Сообщения жизненного цикла, сериализация, сборки и остальной API описаны в [docs/SCRIPTING.md](docs/SCRIPTING.md).

## Командная строка

`zengine` работает с проектами без ручной правки JSON и рассчитан на разработчиков, CI и ИИ-агентов: сцены, объекты,
компоненты, префабы и ассеты, компиляция C# с полной диагностикой, `scripts eval` и свои команды `[CliCommand]`, тесты,
сборка, бенчмарки, профайлинг (`profile capture/trace/recording/compare/memory/rdoc-capture`), моделирование (`model …`),
управление запущенным редактором и игрой (включая `player input`) по локальному JSON-RPC с поддержкой нескольких агентов
(`ZENGINE_SESSION`, `ZENGINE_AGENT`, `ZENGINE_IF_MATCH_REV`, `batch.apply`, `lease.*`, `agent.*`, `events.poll`, шардинг сцен),
JSON-вывод и единые коды выхода.

```bat
zengine.exe -p C:\Games\MyGame scripts compile     rem ошибки C# с файлом и строкой
zengine.exe -p C:\Games\MyGame test run --json     rem тесты проекта
zengine.exe -p C:\Games\MyGame run --headless --frames 300 --screenshot shot.png   rem запуск без окна, со снимком
zengine.exe -p C:\Games\MyGame skill install       rem инструкция для ИИ-агентов (.claude/skills/zengine)
zengine.exe commands                               rem список всех команд
```

Редактор и плеер тоже управляются флагами: `--headless`, `--run-tests`, `--test-script` (скриптовый UI-драйвер),
`zengine-player --record <папка> [--record-fps N]` (каждый кадр в PNG с постоянным шагом игрового времени).
Подробнее о командах читайте в [руководстве по CLI](docs/CLI.md) и [справочнике](docs/CLI-REFERENCE.md). В [наборе скиллов](tools/skills/README.md) есть [пример игры с перезапуском](tools/skills/zengine-game/SKILL.md) и [проверка ввода в плеере](tools/skills/zengine-playtest/SKILL.md).

## Платформы

| Платформа | Графика | Скрипты в игре | Статус |
|---|---|---|---|
| Windows x64 | Direct3D 12, Vulkan | CoreCLR, NativeAOT | основная: редактор и игры |
| Linux x86_64 | Vulkan | CoreCLR, NativeAOT | работа Vulkan подтверждена на реальной машине |
| Браузер | WebGPU, WebGL 2 | интерпретатор Mono (1 или много потоков) | только игры, есть [ограничения](docs/BUILD.md#веб-сборки) |

Как собирать игры под другую ОС с любой из настольных систем, сказано в [docs/BUILD.md](docs/BUILD.md#сборка-игр-под-другую-ос-и-nativeaot).

### Технологии

| Слой | Что используется |
|---|---|
| Движок и редактор | Rust, cargo-воркспейс `rust/`, собственный UI Toolkit |
| Рендер | свои Direct3D 12 и Vulkan на Windows, свой Vulkan на Linux (HLSL → DXC → DXIL и SPIR-V); свои WebGPU и WebGL 2 в вебе (SPIR-V → naga → WGSL и GLSL ES при сборке игры) |
| Скрипты | C# 15, .NET 11, CoreCLR через hostfxr, Roslyn |
| Физика и звук | Rapier; cpal и symphonia |

Лицензии сторонних компонентов перечислены в [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md).

## Документация

| Документ | О чём |
|---|---|
| [Онлайн-вики C# API](https://gitflic.ru/project/batir2006/zengine/wiki) | справочник по всем публичным типам `ZEngine.dll` и руководства по скриптингу |
| [BUILD.md](docs/BUILD.md) | сборка на Windows и Linux, поставка, NativeAOT, веб, тесты, бенчмарки |
| [SCRIPTING.md](docs/SCRIPTING.md) | справочник по скриптам на C# |
| [zengine-modeling](tools/skills/zengine-modeling/SKILL.md) | документация и скилл по полигональному и процедурному моделированию `.zmodel`, скульптингу, стеку материалов, покраске, кистям, выкройкам, сборкам, подгонке по референсам, проверке, упаковке/оптимизации игровых ассетов |
| [CLI.md](docs/CLI.md), [CLI-REFERENCE.md](docs/CLI-REFERENCE.md) | руководство по `zengine` и справочник команд |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | устройство движка и принятые решения |
| [TZ.md](docs/TZ.md), [COVERAGE.md](docs/COVERAGE.md) | функциональное ТЗ и покрытие его требований |
| [API_GAP.md](docs/API_GAP.md) | отличия C# API от Unity (справочник: паритет с Unity — не цель) |
| [BACKLOG.md](docs/BACKLOG.md) | известные ограничения движка, крупные задачи и решения по ним |
| [rust-port.md](docs/rust-port.md) | перенос с C++ на Rust (по-английски); совместимость с C++ больше не требуется, версия на C++ — в ветке `cpp-deprecated` |

## Структура репозитория

| Путь | Что там |
|---|---|
| `rust/crates/zengine-core`, `-math`, `-platform` | базовые типы, математика, окно, ввод, задачи |
| `zengine-scene`, `-ecs`, `-assets`, `-project`, `-basisu`, `-basisu-encode` | сцены и компоненты, нативное ядро ECS, база ассетов, импорт и сжатие текстур, формат проекта |
| `zengine-render`, `-shader-web`, `-gi`, `-gi-data`, `-gi-gpu`, `-ui`, `-anim` | рендер, трансляция шейдеров для веба, глобальное освещение, UI, анимация |
| `zengine-physics`, `-cloth`, `-audio`, `-nav`, `-tilemap`, `-model` | физика, ткань, звук, навигация, тайлмапы, моделирование |
| `zengine-script`, `-engine`, `-build` | хостинг .NET, рантайм, мост C# ↔ движок, сборка игр |
| `zengine-editor` (`-core`, `-graphs`, `-scripting`, `-tools`, `-ui`), `-player`, `-cli`, `-remote` | редактор, плеер, CLI, сервер управления |
| `zengine-bench` | генератор проекта для бенчмарков |
| `managed/` | ZEngine.dll (API скриптов, загрузчик сборок, Roslyn) и хост .NET веб-плеера |
| `packages/`, `assets/` | встроенные пакеты, шрифты, логотип и иконки |
| `scripts/`, `tools/` | сборка поставки, DXC, бенчмарки, генераторы кода и справки |
| `docs/` | документация |

## Лицензия

ZEngine распространяется под лицензией [MIT](LICENSE). Лицензии сторонних компонентов перечислены в [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md).
