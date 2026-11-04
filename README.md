<img src="assets/branding/zengine-logo.svg" alt="ZEngine" width="96" align="right">

# ZEngine

Редактор и рантайм интерактивных 3D‑приложений, реализованный по функциональному ТЗ ([docs/TZ.md](docs/TZ.md)).

| Слой | Технология |
|---|---|
| Ядро движка, рендеринг, физика, аудио, редактор | **Rust** (cargo-воркспейс `rust/`), wgpu (Direct3D 12 / Vulkan / Metal / OpenGL), собственный UI Toolkit (редактор) |
| Шейдеры | HLSL → DXC (SPIR-V) → naga |
| Скриптинг | **C# 14 на .NET 10 / CoreCLR** (Mono не используется), компиляция Roslyn прямо в редакторе |
| Физика | Rapier (3D и 2D) |
| Звук | cpal + symphonia |

> Движок переписан с C++ на Rust (см. [docs/rust-port.md](docs/rust-port.md)); форматы проектов не изменились.
> Последняя версия на C++ — в ветке `cpp-deprecated`.

> Облачные сервисы и учётные записи в проект **не входят** (по требованию).
> Это рабочий вертикальный срез всех ключевых подсистем (две вехи), а не полный клон Unity.
> Что реализовано и чего нет — в [docs/COVERAGE.md](docs/COVERAGE.md).

## Что умеет

* **Редактор**: докинг‑окна (Hierarchy, Scene, Game, Inspector, Project, Console), гизмо перемещения/вращения/масштаба,
  выбор кликом и рамкой, скрытие/запрет выбора объектов в Scene view, перспектива/изометрия и гизмо ориентации,
  undo/redo, префабы (как ассеты), копирование/удаление/переименование, drag & drop,
  Play/Pause/Step, сохранение и загрузка сцен, настройки проекта, сборка игры. Один проект открывается только
  одним экземпляром редактора.
* **Сцена**: GameObject + компоненты (Transform, Camera, Light, MeshRenderer, Rigidbody, коллайдеры, CharacterController,
  суставы, Animator, UI, AudioSource/Listener, Script). Сцены и префабы — детерминированный текстовый JSON (удобно для VCS).
  Множественное выделение, префабы с переопределениями (Apply/Revert/Unpack).
* **Анимация**: клипы свойств, контроллеры‑автоматы, окна Animation (dope sheet/кривые/запись) и Animator (граф).
* **UI**: Canvas/RectTransform, Image, Text, Button, Toggle, Slider, события в C#, правка прямоугольников в Game view.
* **Физика**: слои и матрица столкновений, запросы (Raycast/Linecast, Sphere/Box/CapsuleCast, `*All`, Overlap,
  пакетные лучи), контроллер персонажа, суставы.
* **Профайлер**: окно Profiler (время кадра по областям, память, счётчики).
* **Графика и контент**: импорт glTF/GLB и FBX со скелетной анимацией, частицы, спрайты и 2D‑режим, постобработка (HDR,
  bloom, тонмаппинг), прозрачные и cutout‑материалы, шрифты TTF.
* **Сервисы игры**: PlayerPrefs, геймпад (gilrs), курсор, отладочные линии, ограничение частоты кадров.
* **Ассеты**: GUID в `.meta`, импорт PNG/JPG/BMP/TGA (настройки импорта: тип, sRGB, mip‑карты, wrap, фильтрация,
  максимальный размер, сжатие BC1/BC3), OBJ, WAV/MP3/FLAC, материалы `.mat`. Результаты импорта текстур и OBJ
  кэшируются в `Library/Imported` (попадают в сборку игры); текстуры и аудио сцены декодируются параллельно при её загрузке.
* **Скрипты на C# 14**: `MonoBehaviour` с `Awake/OnEnable/Start/Update/LateUpdate/FixedUpdate/OnDisable/OnDestroy`,
  `OnCollisionEnter/Exit`, `OnTriggerEnter/Exit`, корутины, сериализуемые поля в Inspector (включая массивы,
  `List<T>` и вложенные `[Serializable]` типы), горячая перезагрузка.
* **Рендеринг**: один прямой (forward) пайплайн для всех проектов, PBR (металлик/шероховатость, GGX),
  направленный/точечный/прожекторный свет, каскадные тени и тени точечного и прожекторного света с PCF, текстуры с
  mip‑уровнями, небо, HDR и постобработка через объёмы, линейное освещение + sRGB; готовое освещение без настройки
  (атмосфера, непрямой свет от зондов в реальном времени, отражения по экрану, автоэкспозиция; настройка проекта `autoLighting`); Frame Debugger и трассы
  профайлера `GPU.<проход>` / `CPU.<проход>`.
* **Сборка**: «Build Player» собирает автономную папку игры (`<Игра>.exe`, `managed/`, `dotnet/` — рантайм .NET 10,
  так что игрокам .NET ставить не нужно, `Assets/`, скрипты в `Assembly-CSharp.dll`; Roslyn в игру не попадает),
  шейдеры компилируются заранее с отсечением неиспользуемых вариантов `shader_feature`.
* **Тесты проекта**: атрибуты `[Test]`/`[TestCase]`/`[ZEngineTest]`, async‑тесты, LogAssert, замеры производительности,
  окно Test Runner (Edit/Play Mode), запуск из командной строки с отчётом NUnit XML.
* **Командная строка `zengine`** для разработчиков, CI и ИИ‑агентов: проекты, сцены, объекты, компоненты, префабы и ассеты
  без ручной правки JSON, компиляция C# с полной диагностикой, `scripts eval` и свои команды `[CliCommand]`, тесты,
  сборка, headless‑запуск со скриншотом, бенчмарки; управление запущенным редактором и игрой по локальному JSON‑RPC;
  JSON‑вывод и единые коды выхода ([docs/CLI.md](docs/CLI.md), справочник — [docs/CLI-REFERENCE.md](docs/CLI-REFERENCE.md)).
  Инструкцию для агентов `zengine skill install` кладёт в проект (skill Claude Code или `AGENTS.md`).
* **Автоматизация**: `--build`, `--create-project`, `--run-tests`, `--test-script` (скриптовый UI‑драйвер), `--headless` (плеер и
  редактор: окно не показывается, рендер во внеэкранный буфер), `zengine-player --record <папка> [--record-fps N]` (каждый кадр в
  PNG с постоянным шагом игрового времени; из скриптов — `ScreenCapture.CaptureScreenshot`, `Time.captureFramerate`).

## Требования

* Windows 10/11 x64 с GPU Direct3D 12 или Vulkan (основная платформа; без них — OpenGL, пока без теней); Linux и macOS собираются, но пока не проверены
* Rust 1.99.1 (`rustup`), .NET 10 SDK
* DirectX Shader Compiler с выводом SPIR-V: `scripts\fetch-dxc.ps1` кладёт официальный релиз в `rust\.dxc`
  (dxc.exe из Windows SDK собран без SPIR-V); на Linux — см. [Linux](#linux)
* Доступ в интернет при первой сборке (crates.io, NuGet-пакет Roslyn)

## Сборка

```bat
powershell -ExecutionPolicy Bypass -File scripts\fetch-dxc.ps1
cd rust
cargo build --release
```

Результат: `rust\target\release\zengine-editor.exe` и `zengine-player.exe`. Переносимая папка со всем нужным рядом с
исполняемыми файлами (`managed\`, `packages\`, `fonts\`, `dxc\`):

```bat
powershell -ExecutionPolicy Bypass -File scripts\dist.ps1          rem → dist\ (-Config Debug, -Prefix <папка>)
```

Управляемый слой (ZEngine.dll и Roslyn) по умолчанию прекомпилируется ReadyToRun — редактор стартует и впервые
компилирует скрипты быстрее; `-NoReadyToRun` даёт обычную IL-сборку (быстрее собирается). При запуске из
`rust\target` без `dist` путь к управляемому слою задаёт переменная `ZENGINE_MANAGED_DIR`.

#### Сборка игр под другую ОС и NativeAOT

Build Settings (и `zengine build --target windows|linux --backend coreclr|aot`) собирают игру под Windows x64 или
Linux x64 с любой из этих ОС, со скриптами на одном из двух бэкендов:

| Бэкенд | Что в сборке | Под какую ОС |
|---|---|---|
| CoreCLR (JIT) | `managed\` (ZEngine.dll и сборки скриптов) и `dotnet\` (рантайм .NET, ставить .NET игрокам не нужно) | любую |
| NativeAOT | `managed\GameAssembly.dll` / `GameAssembly.so`: ZEngine и скрипты, скомпилированные в машинный код (без рантайма .NET, быстрее старт, меньше сборка) | только ОС, на которой работает редактор |

Плеер, рантайм .NET и DXC другой ОС редактор берёт из `players\<rid>\` рядом с собой (`win-x64`, `linux-x64`) или из
папки в `ZENGINE_PLAYERS_DIR`. Их раскладывает dist-скрипт:

```bat
powershell -ExecutionPolicy Bypass -File scripts\dist.ps1 -Players linux-x64   rem или отдельно: scripts\players.ps1 -Rid linux-x64
```

Linux-плеер с Windows собирается кросс-компиляцией: `cargo install cargo-zigbuild`, zig (`pip install ziglang` или
`zig` в PATH), `rustup target add x86_64-unknown-linux-gnu` (скрипт добавит сам). Плеер линкуется с glibc 2.28 и с
заглушками `libasound.so.2` и `libudev.so.1`, настоящие библиотеки подгружаются на машине игрока. Рантайм .NET
скачивается из NuGet (`Microsoft.NETCore.App.Runtime.<rid>` той же версии, что установлена здесь), DXC берётся с GitHub.
На Linux то же делает `scripts/build-linux.sh --dist --players` (Windows-плеер через mingw-w64,
`x86_64-pc-windows-gnu`). Linux-сборка, сделанная на Windows, дополнительно упаковывается в `<папка>.tar.gz`: только
так сохраняется бит исполнения у плеера. Переносите на Linux этот архив, а не папку.

NativeAOT нужен .NET 10 SDK и линкер платформы: на Windows — Visual Studio с «Desktop development with C++», на
Linux — clang или gcc. Редактор пишет `Library\AotBuild\GameAssembly.csproj` и вызывает `dotnet publish`. Первая
сборка скачивает ILCompiler из NuGet, следующие занимают около 15 с. Для компиляции нужен вариант ZEngine.dll без
Roslyn — `managed\aot\ZEngine.dll`: его собирает `dist.ps1`, вручную —
`dotnet build managed\ZEngine -c Release -p:ZEngineAot=true -p:BaseIntermediateOutputPath=obj/aot/ -o <managed>\aot`.
Под NativeAOT рефлексия видит только заранее известные generic-инстанциации. Поэтому редактор пишет для типов полей
скриптов (`List<Item>`, `NativeArray<float>`…) директивы `rd.xml`, а Jobs и Burst обходятся без генерации кода.
Отличия от CoreCLR: нет `zengine scripts eval` в плеере и горячей перезагрузки скриптов (в собранной игре её и так нет).

#### Веб-сборки

Платформа Web в Build Settings (и `zengine build --target web`) собирает игру для браузера с WebGL 2: `index.html`,
плеер и `game.pak` (сцены, ассеты и шейдеры, заранее скомпилированные под WebGL). Плееров два:

* игра без скриптов C# получает лёгкий плеер — `zengine-player.js` и `zengine_player.wasm`;
* игра со скриптами — плеер с .NET в `_framework\`: рантайм Mono для browser-wasm и движок, слинкованные в один
  модуль wasm. Скрипты компилируются под платформу WebGL (define `ZENGINE_WEBGL`, без `ZENGINE_STANDALONE`)
  и кладутся в `game.pak`; в браузере их выполняет интерпретатор Mono, так что пересобирать плеер под игру не нужно.

Страницу нужно открывать с HTTP-сервера, не через `file://`: Build And Run сам раздаёт папку сборки на `127.0.0.1` и
открывает её в браузере по умолчанию, для публикации подойдёт любой статический хостинг (MIME `application/wasm` для
`.wasm`). Звук запускается после первого клика или нажатия клавиши — так требуют браузеры.

Плееры для браузера редактор берёт из `players\web\` (с .NET — из `players\web\dotnet\`). Их собирают Emscripten SDK
3.1.56 и, для плеера с .NET, отдельный .NET SDK с workload `wasm-tools` в `rust\.dotnet` (в системный .NET workload
без прав администратора не поставить; workload приносит свой Emscripten той же версии). Оба скрипта скачивают около
1,5 ГБ:

```bat
powershell -ExecutionPolicy Bypass -File scripts\fetch-emsdk.ps1        rem Emscripten SDK в rust\.emsdk
powershell -ExecutionPolicy Bypass -File scripts\fetch-dotnet-wasm.ps1  rem .NET SDK + wasm-tools в rust\.dotnet
powershell -ExecutionPolicy Bypass -File scripts\players.ps1 -Rid web    rem или scripts\dist.ps1 -Players web
```

Ограничения: нет теней, пробников отражений, compute-шейдеров и VFX Graph; нет HTTP-запросов, геймпадов и буфера
обмена; потоков нет — задачи (Jobs) и декодирование звука идут на основном потоке. Скрипты выполняет интерпретатор
(без AOT), они не могут вызывать нативный код (`DllImport`, `[UnmanagedCallersOnly]`), сборки не выгружаются.
Модули wasm не оптимизируются `wasm-opt`, библиотека классов .NET не триммируется: сборка со скриптами весит
около 45 МБ, без них — около 20 МБ.

Профили cargo (`rust\Cargo.toml`, линкер — `rust\.cargo\config.toml`):

| Профиль | Для чего | Настройки |
|---|---|---|
| `dev` (`cargo build`) | повседневная разработка | свои крейты `opt-level = 1`, зависимости `opt-level = 3`; отладочная информация — только номера строк (бэктрейсы, крэш-репорты) |
| `release` (`--release`) | бенчмарки, тесты в release | обычный release, быстро пересобирается |
| `dist` (`--profile dist`) | `scripts\dist.ps1 -Config Release` | fat LTO, `codegen-units = 1`: на 5–25% быстрее release, сборка — минуты |

На Windows линкует `rust-lld` из тулчейна (быстрее `link.exe`). Чтобы пройти крейт отладчиком без «optimized out»,
временно добавьте `[profile.dev.package.<крейт>]` с `opt-level = 0` и `debug = "full"`.

Тесты (бывшие smoke-тесты C++ — интеграционные тесты крейтов; тестам скриптинга нужен .NET SDK, они сами
собирают `managed\`):

```bat
cd rust
cargo test --workspace
cargo clippy --all-targets -- -D warnings
```

Интеграционные тесты крейта собраны в один исполняемый файл `tests/it/main.rs`, файлы `tests/it/*.rs` — его модули:
так крейт и его зависимости линкуются один раз, а не на каждый файл (exe с PDB — сотни МБ). Новый файл тестов
кладите в `tests/it/` и добавляйте `mod` в `main.rs`: без него файл не компилируется и его тесты молча не
запускаются, а файл прямо в `tests/` cargo соберёт отдельным exe. Отдельными остаются тесты, запускающие CoreCLR (он
стартует один раз на процесс): `bench_micro`, `bridge_assemblies`, `bridge_scripting`, `scripting` в
`zengine-engine`, `scripting_tools` в `zengine-editor`, `runtime` в `zengine-script`. Один модуль:
`cargo test -p zengine-render --test it shaders::`.

Бенчмарки:

```bat
scripts\bench.cmd before              rem полный прогон → build\bench\before\*.json (quick вторым аргументом — короткий)
python tools\bench\compare.py build\bench\before build\bench\after
```

Скрипт собирает редактор, плеер и генератор (`cargo build --release`), генерирует проект со стресс-сценами
(`zengine-bench-gen`, крейт `rust/crates/zengine-bench`), собирает плеер и меряет кадры плеера и редактора в
headless-режиме, без окна и swap chain (`--headless --bench out.json [--warmup N] [--frames N]`: перцентили, треки
профайлера CPU/GPU, draw calls, аллокации C#, время старта и загрузки сцены), а также микробенчмарки подсистем
(`cargo test --release -p zengine-engine --test bench_micro`, JSON в `ZENGINE_BENCH_MICRO_OUT`). GPU-треки — время между
таймстемпами прохода, в CPU-bound кадре они включают простой GPU.

### Linux

Сборка на Linux (x86_64, X11 или Wayland, GPU с Vulkan) пока не проверялась на реальной машине — если что-то
не собирается, это ожидаемо, сообщайте.

Быстрый путь — `scripts/build-linux.sh`: проверяет инструменты и заголовки, скачивает DXC в `rust/.dxc`, собирает
release и кладёт рядом с бинарниками в `rust/target/release` всё нужное для запуска (`managed/` — без него C#-скрипты
не компилируются, `packages/`, `fonts/`, `dxc/`), так что `rust/target/release/zengine-editor` сразу работает (`--debug`, `--test` — ещё и тесты, `--dist [папка]` — переносимая папка как у `dist.ps1`, без `pwsh`;
`--help` — все флаги). Если .NET 10 SDK не найден, скрипт ставит его в `~/.dotnet`
(`dotnet-install.sh` от Microsoft, без sudo); остальные системные пакеты (шаг 1) и Rust (шаг 2) он не ставит. Ниже — то же вручную.

1. Системные пакеты: компилятор C и `pkg-config`, заголовки ALSA (звук, cpal) и libudev (геймпады, gilrs),
   драйвер Vulkan. Debian / Ubuntu:

   ```bash
   sudo apt install build-essential pkg-config libasound2-dev libudev-dev libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 dotnet-sdk-10.0
   ```

   Fedora:

   ```bash
   sudo dnf install gcc pkgconf-pkg-config alsa-lib-devel systemd-devel vulkan-loader mesa-vulkan-drivers libxkbcommon-x11 dotnet-sdk-10.0
   ```

   Если в репозиториях дистрибутива нет .NET 10, поставьте SDK скриптом `dotnet-install.sh` с сайта Microsoft.
2. Rust через [rustup](https://rustup.rs); нужная версия (1.99.1) подтянется сама по `rust/rust-toolchain.toml`.
3. DXC с выводом SPIR-V: из того же релиза, что берёт `scripts/fetch-dxc.ps1`
   ([v1.9.2609](https://github.com/microsoft/DirectXShaderCompiler/releases/tag/v1.9.2609)), скачайте архив
   `linux_dxc_*.x86_x64.tar.gz` и распакуйте в `rust/.dxc`, чтобы получилось `rust/.dxc/bin/dxc`:

   ```bash
   mkdir -p rust/.dxc && tar -xzf ~/Downloads/linux_dxc_*.x86_x64.tar.gz -C rust/.dxc
   ```

   Вместо этого можно указать путь к `dxc` в переменной `ZENGINE_DXC` или положить его в `PATH`.
4. Сборка и тесты:

   ```bash
   cd rust
   cargo build --release
   cargo test --workspace
   ```

   Результат: `rust/target/release/zengine-editor` и `zengine-player`.
5. Переносимая папка `dist/` — тем же скриптом через PowerShell 7 (`pwsh`, пакет `powershell`), он сам выбирает
   `linux-x64` для управляемого слоя:

   ```bash
   pwsh scripts/dist.ps1
   ```

   Без `pwsh` при запуске из `rust/target/release` соберите управляемый слой вручную и укажите его через
   `ZENGINE_MANAGED_DIR`:

   ```bash
   dotnet publish managed/ZEngine/ZEngine.csproj -c Release -r linux-x64 --self-contained false -o rust/target/release/managed
   mkdir -p rust/target/release/fonts && cp assets/fonts/Roboto-Medium.ttf rust/target/release/fonts/DefaultFont.ttf
   ZENGINE_MANAGED_DIR=$PWD/rust/target/release/managed rust/target/release/zengine-editor
   ```

Скрипт бенчмарков `scripts/bench.cmd` есть только для Windows.

## Запуск

```bat
zengine-editor.exe                                  rem стартовый экран: новый / открыть проект
zengine-editor.exe --project C:\Games\MyGame        rem открыть проект
zengine-editor.exe --create-project C:\Games\New    rem создать проект из шаблона (без окна)
zengine-editor.exe --project C:\Games\MyGame --build C:\Games\MyGame\Build\Win64   rem собрать плеер (CI)
zengine-player.exe --project C:\Games\MyGame        rem запустить проект без редактора
zengine.exe -p C:\Games\MyGame run --headless --frames 300 --screenshot shot.png   rem то же без окна, со снимком
zengine.exe -p C:\Games\MyGame test run --json     rem тесты; список всех команд: zengine commands
zengine.exe -p C:\Games\MyGame scripts compile     rem ошибки C# с файлом и строкой
zengine.exe -p C:\Games\MyGame skill install       rem инструкция для ИИ-агентов (.claude/skills/zengine)
```

Горячие клавиши: `Q/W/E/R` инструменты, `F` — к выделенному, `H` — скрыть/показать выделенное в Scene view, `Ctrl+Z/Y` undo/redo, `Ctrl+D` дублировать,
`Del` удалить, `Ctrl+S` сохранить, `Ctrl+P` Play, `Ctrl/Shift+клик` — множественное выделение. Камера сцены: ПКМ+WASD/QE — полёт, СКМ — панорама,
Alt+ЛКМ — орбита, колесо — приближение.

## Структура репозитория

```
rust/      движок, редактор и плеер (cargo-воркспейс: zengine-core, -scene, -assets, -render, -physics, -anim,
           -audio, -nav, -tilemap, -ui, -script, -engine, -player, -editor …)
managed/   ZEngine.dll — API скриптов, загрузчик сборок, Roslyn-компилятор (C# 14 / .NET 10)
packages/  встроенные пакеты
assets/    общие ресурсы (шрифт интерфейса по умолчанию)
scripts/   DXC, сборка поставки, бенчмарки
tools/     генератор справки по API, сравнение бенчмарков
docs/      ТЗ, архитектура, справочник по скриптам, матрица покрытия, заметки о переносе на Rust
```

Подробнее: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/SCRIPTING.md](docs/SCRIPTING.md),
[docs/rust-port.md](docs/rust-port.md).
