# Сборка и разработка

Как собрать движок из исходников, упаковать поставку, собирать игры под другие платформы и запускать проверки.
Коротко о проекте и быстрый старт — в [README](../README.md).

* [Требования](#требования)
* [Сборка на Windows](#сборка-на-windows)
* [Сборка на Linux](#сборка-на-linux)
* [Сборка игр под другую ОС и NativeAOT](#сборка-игр-под-другую-ос-и-nativeaot)
* [Веб-сборки](#веб-сборки)
* [Профили cargo](#профили-cargo)
* [Версии](#версии)
* [Тесты](#тесты)
* [Бенчмарки](#бенчмарки)

## Требования

* Windows 10/11 x64 с GPU Direct3D 12 (основная платформа) или Linux x86_64 с GPU Vulkan
* Rust 1.101.0 через `rustup`, .NET 11 SDK
* DirectX Shader Compiler с выводом SPIR-V: `scripts\fetch-dxc.ps1` кладёт официальный релиз в `rust\.dxc`
  (dxc.exe из Windows SDK собран без SPIR-V); на Linux — см. [Сборка на Linux](#сборка-на-linux)
* Доступ в интернет при первой сборке (crates.io, NuGet-пакет Roslyn)

## Сборка на Windows

```bat
powershell -ExecutionPolicy Bypass -File scripts\fetch-dxc.ps1
cd rust
cargo build --release
```

Результат: `rust\target\release\zengine-editor.exe` и `zengine-player.exe`. Переносимая папка со всем нужным рядом с
исполняемыми файлами (`managed\`, `packages\`, `fonts\`, `dxc\`):

```bat
scripts\build-release.cmd    rem → dist\ для выпуска игр: плеер с fat LTO
scripts\build-fast.cmd       rem → dist\ быстрее: плеер с thin LTO
```

Оба — обёртки над `scripts\dist.ps1` (без `-Fast` и с ним) и передают ему свои аргументы (`-Config Debug`,
`-Prefix <папка>`, `-Players ...`). Плееры для сборки игр под каждую площадку — отдельными скриптами, в
`dist\players\<rid>\` (обёртки над `scripts\players.ps1 -Rid ...`, подробности ниже):

```bat
scripts\player-windows.cmd   rem players\win-x64\
scripts\player-linux.cmd     rem players\linux-x64\ (кросс-компиляция cargo-zigbuild)
scripts\player-web.cmd       rem players\web\ и players\web-mt\ (WebGPU и WebGL 2, плеер с .NET, одно- и многопоточный)
```

Управляемый слой (ZEngine.dll и Roslyn) по умолчанию прекомпилируется ReadyToRun — редактор стартует и впервые
компилирует скрипты быстрее; `-NoReadyToRun` даёт обычную IL-сборку (быстрее собирается). Rust-часть собирается двумя параллельными `cargo`:
плеер — с fat LTO (профиль `dist`), редактор и `zengine` — обычным `release` без LTO. `-Fast` собирает плеер с thin LTO (`dist-thin`, плеер на 1–9% медленнее) — чтобы
попробовать dist, а не выпускать игры. При запуске из
`rust\target` без `dist` путь к управляемому слою задаёт переменная `ZENGINE_MANAGED_DIR`.

На Windows обе команды и `player-windows.cmd` в Release используют фичу `dist-stamp`.
Номер коммита и пометку `+dirty` утилита `zengine-stamp` записывает в ресурсы копий exe при упаковке.
Смена этих данных сама по себе больше не запускает LTO. При изменении кода плеера или его зависимостей
Cargo по-прежнему пересобирает плеер с выбранным уровнем оптимизации. Для выпуска берите файлы из
`dist\` или заданного `-Prefix`. Промежуточные exe в `rust\target` у такой сборки показывают `unstamped`.
Обычная команда `cargo build --release` по-прежнему встраивает номер сборки при компиляции.

### Быстрый цикл на Windows

Для проверки кода из `rust\` запустите `cargo check -p zengine-scene`, подставив изменённый крейт.
Для запуска редактора достаточно `cargo build -p zengine-editor`, для плеера — `cargo build -p zengine-player`.
Отдельная сборка плеера исключает `zengine-model` и инструменты редактора.

Если нужна вся папка с редактором, плеером и C#, из корня репозитория выполните

```bat
scripts\build-fast.cmd -Config Debug -NoReadyToRun -Prefix .\Temp\Dev
```

С `-Config Debug` все три exe собираются одним вызовом Cargo в профиле `dev` без LTO.
Управляемый слой остаётся в Release. Без `-Config Debug` скрипт `build-fast.cmd` использует два профиля
и ThinLTO для основного плеера. У дополнительных плееров из `-Players` в Release остаётся профиль `dist`.
Собирайте их по мере надобности. Одновременные сборки Windows и Linux могут ждать блокировку каталога `target/dist`.

Если редактор запущен из `dist\`, задайте другой `-Prefix`. На Windows скрипт проверяет возможность
заменить все три exe до запуска Cargo и ещё раз перед копированием.

## Сборка на Linux

Сборка на Linux (x86_64, X11 или Wayland, GPU с Vulkan) проверена запуском 2026-11-25 на CachyOS: NVIDIA RTX 3050
Laptop (драйвер 620.70.06), Wayland (niri) и XWayland. Работают плеер и редактор в окне, headless-рендер со
скриншотом и `cargo test --workspace`; тесты `vulkan::` проходят под слоем проверки
(`vulkan-validation-layers` 1.4.363.1 установлен), весь набор `zengine-render` на Vulkan с `ZENGINE_VULKAN_DEBUG=1`
не даёт сообщений слоя. Не проверены native Xorg (только XWayland), звук и геймпады.

Быстрый путь — `scripts/build-linux.sh`: проверяет инструменты и заголовки, скачивает DXC в `rust/.dxc`, собирает
release и кладёт рядом с бинарниками в `rust/target/release` всё нужное для запуска (`managed/` — без него C#-скрипты
не компилируются, `packages/`, `fonts/`, `dxc/`), так что `rust/target/release/zengine-editor` сразу работает (`--debug`, `--test` — ещё и тесты, `--dist [папка]` — переносимая папка как у `dist.ps1`, без `pwsh`;
`--help` — все флаги). Если .NET 11 SDK не найден, скрипт ставит его в `~/.dotnet`
(`dotnet-install.sh` от Microsoft, без sudo); остальные системные пакеты (шаг 1) и Rust (шаг 2) он не ставит. Ниже — то же вручную.

1. Системные пакеты: компилятор C и `pkg-config`, заголовки ALSA (звук, cpal) и libudev (геймпады, gilrs),
   драйвер Vulkan. Debian / Ubuntu:

   ```bash
   sudo apt install build-essential pkg-config libasound2-dev libudev-dev libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 dotnet-sdk-11.0
   ```

   Fedora:

   ```bash
   sudo dnf install gcc pkgconf-pkg-config alsa-lib-devel systemd-devel vulkan-loader mesa-vulkan-drivers libxkbcommon-x11 dotnet-sdk-11.0
   ```

   Если в репозиториях дистрибутива нет .NET 11, поставьте SDK скриптом `dotnet-install.sh` с сайта Microsoft.
2. Установите [rustup](https://rustup.rs). При запуске Cargo из `rust/` rustup выберет компилятор
   из [rust/rust-toolchain.toml](../rust/rust-toolchain.toml).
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

## Сборка игр под другую ОС и NativeAOT

Build Profiles (и `zengine build --profile <имя>` / `--target windows|linux --backend coreclr|aot`) собирают игру под Windows x64 или
Linux x64 с любой из этих ОС, со скриптами на одном из двух бэкендов:

| Бэкенд | Что в сборке | Под какую ОС |
|---|---|---|
| CoreCLR (JIT) | `managed\` (ZEngine.dll и сборки скриптов) и `dotnet\` (рантайм .NET, ставить .NET игрокам не нужно) | любую |
| NativeAOT | `managed\GameAssembly.dll` / `GameAssembly.so`: ZEngine и скрипты, скомпилированные в машинный код (без рантайма .NET, быстрее старт, меньше сборка) | только ОС, на которой работает редактор |

По умолчанию игры для Windows и Linux запускаются в полноэкранном окне без рамки (`FullScreenWindow`).
При запуске плеер берёт разрешение рабочего стола текущего монитора в физических пикселях. Режим можно
изменить в **Project Settings → Player → Window & Cursor → Default fullscreen mode**. Для разового запуска
в окне подойдут аргументы игры `--fullscreen-mode windowed --width 1280 --height 720`.

Плеер, ZEngine.dll (`managed\`), рантайм .NET и DXC другой ОС редактор берёт из `players\<rid>\` рядом с собой
(`win-x64`, `linux-x64`) или из папки в `ZENGINE_PLAYERS_DIR`. Собственный `managed\` редактора в такую сборку не
идёт: его ZEngine.dll — ReadyToRun-код под ОС редактора, и рантайм .NET другой ОС его не загружает
(`Failed to bind managed entry point (0x8007000B)`). В `players\<rid>\managed\` лежит обычная IL-сборка. Всё это
раскладывает dist-скрипт:

```bat
scripts\player-linux.cmd   rem или вместе с dist: scripts\build-release.cmd -Players linux-x64
```

Linux-плеер с Windows собирается кросс-компиляцией: `cargo install cargo-zigbuild`, zig (`pip install ziglang` или
`zig` в PATH), `rustup target add x86_64-unknown-linux-gnu` (скрипт добавит сам). Плеер линкуется с glibc 2.28 и с
заглушками `libasound.so.2` и `libudev.so.1`, настоящие библиотеки подгружаются на машине игрока. Рантайм .NET
скачивается из NuGet (`Microsoft.NETCore.App.Runtime.<rid>` той же версии, что установлена здесь), DXC берётся с GitHub.
На Linux то же делает `scripts/build-linux.sh --dist --players` (Windows-плеер через mingw-w64,
`x86_64-pc-windows-gnu`). Linux-сборка, сделанная на Windows, дополнительно упаковывается в `<папка>.tar.gz`: только
так сохраняется бит исполнения у плеера. Переносите на Linux этот архив, а не папку.

NativeAOT нужен .NET 11 SDK и линкер платформы: на Windows — Visual Studio с «Desktop development with C++», на
Linux — clang или gcc. Редактор пишет `Library\AotBuild\GameAssembly.csproj` и вызывает `dotnet publish`. Первая
сборка скачивает ILCompiler из NuGet, следующие занимают около 15 с. Для компиляции нужен вариант ZEngine.dll без
Roslyn — `managed\aot\ZEngine.dll`: его собирает `dist.ps1`, вручную —
`dotnet build managed\ZEngine -c Release -p:ZEngineAot=true -p:BaseIntermediateOutputPath=obj/aot/ -o <managed>\aot`.
Под NativeAOT рефлексия видит только заранее известные generic-инстанциации. Поэтому редактор пишет для типов полей
скриптов (`List<Item>`, `NativeArray<float>`…) директивы `rd.xml`, а Jobs и Burst обходятся без генерации кода.
Отличия от CoreCLR: нет `zengine scripts eval` в плеере и горячей перезагрузки скриптов (в собранной игре её и так нет).

## Веб-сборки

Профиль для платформы Web в Build Profiles (и `zengine build --target web`) собирает игру для браузера: `index.html`, плеер и
`game.pak` (сцены, ассеты и шейдеры, заранее скомпилированные для обоих API браузера). Плеер рисует через WebGPU — свой
бэкенд движка на `webgpu.h` (порт `emdawnwebgpu` Emscripten), тот же рендерер, что на D3D12 и Vulkan. Где браузер не даёт
WebGPU, он берёт WebGL 2 (свой бэкенд поверх Emscripten GLES 3.0, с урезанной графикой, см. ограничения ниже); `?webgl` в адресе страницы включает
WebGL 2 принудительно. Плееров два:

* игра без скриптов C# получает лёгкий плеер — `zengine-player.js` и `zengine_player.wasm.z`;
* игра со скриптами — плеер с .NET в `_framework\`: рантайм Mono для browser-wasm и движок, слинкованные в один
  модуль wasm. Скрипты компилируются под платформу WebGL (define `ZENGINE_WEBGL`, без `ZENGINE_STANDALONE`)
  и кладутся в `game.pak`; в браузере их выполняет интерпретатор Mono, так что пересобирать плеер под игру не нужно.
  При сборке редактор автоматически обрезает неиспользуемые члены framework-сборок через `ILLink` и конвертирует
  результат обратно в webcil (`.wasm`) с пересчётом `payloadSize`/`hash` в `dotnet.js` (`coreAssembly` сохраняется
  без изменения токенов метаданных под предлинкованный `dotnet.native.wasm`). Для этого используются IL-копии
  `ZEngine.Web.dll`/`ZEngine.dll` из `players\web[-mt]\dotnet\il\` (их копирует `scripts\players.ps1`; ключ
  `-WithFrameworkIl` добавляет туда же framework IL для автономного дистрибутива), framework IL из `rust\.dotnet\packs`
  и инструменты `illink.dll` / `Microsoft.NET.WebAssembly.Webcil.dll` из `dotnet\il\tools\` или локального NuGet-кэша.
  Если инструментов нет или задано `ZENGINE_WEB_IL_TRIM=0`, сборка с предупреждением откатывается на обрезку по графу
  сборок (учитывая `Assets/link.xml`).

Страницу нужно открывать с HTTP-сервера, не через `file://`: Build And Run сам раздаёт папку сборки на `127.0.0.1` и
открывает её в браузере по умолчанию, для публикации подойдёт любой статический хостинг, настраивать сжатие на нём не
нужно. Сборка сжимает сама: файлы `.wasm` лежат как `<имя>.z` (deflate), в `game.pak` сжат каждый файл, которому это
помогает, а запечённое освещение (`.lighting`) идёт в упакованном виде с лайтмапами в half-float. Страница распаковывает
всё это в браузере (`DecompressionStream`) по мере скачивания. Звук запускается после первого клика или нажатия
клавиши — так требуют браузеры.

Скачанное страница хранит в Cache API браузера под версией сборки (хэш её файлов, адреса вида `game.pak?v=<версия>`):
повторное открытие той же сборки берёт из сети только страницу и js-модули, а пересобранная игра скачивается заново
и со старой не смешивается. Настраивать кэширование на хостинге поэтому не нужно; Cache API есть у страниц на https и
на localhost. Шрифт текста по умолчанию едет в `game.pak` (`fonts/DefaultFont.ttf`): системных шрифтов у плеера в
браузере нет.

Сжатые текстуры (`Compression: Normal`) веб-сборка кладёт в формате Basis Universal: ETC1S в файле KTX2, со всеми
мипами. Плеер при загрузке перекодирует его в то, что читает GPU: в BC1/BC3 в браузерах на ПК, в ETC2 или ASTC на
телефонах и планшетах, а где нет ни одного из них — в несжатый RGBA8 (в 4–8 раз больше видеопамяти).
Файл ETC1S в несколько раз меньше BC, но заметно грубее его на резких цветных границах. Кодирование
долгое — от секунды до нескольких на текстуру, поэтому результат хранится в `Library\BuildTextures` и служит
следующим сборкам, пока не изменятся исходник и его настройки импорта. Сборки под Windows и Linux остаются на BC.

Видеокарту странице выбирает браузер. Chrome и Edge на Windows не смотрят на `powerPreference` (ни в WebGPU, ни в
WebGL 2) и отдают всем страницам ту видеокарту, что Windows назначила браузеру, — на ноутбуке это встроенная. Страница
видит это сама: на встроенной Intel под Windows она показывает поверх игры подсказку (по-русски или по-английски, по
языку браузера), как назначить браузеру дискретную видеокарту в «Параметры → Система → Дисплей → Графика»; закрытая
подсказка на этом сайте больше не появляется. Встроенные AMD от дискретных по имени не отличить, им подсказки нет.

Плееры для браузера редактор берёт из `players\web\` (и `players\web-mt\` при включённой в профиле сборки опции
«Enable Multithreading», с .NET — из `players\web[-mt]\dotnet\`). Их
собирают Emscripten SDK 6.0.2 в `rust\.emsdk` и, для плеера с .NET, отдельный .NET SDK 11 с workload `wasm-tools`
(и `wasm-experimental` для `web-mt`) в `rust\.dotnet` (в системный .NET workload без прав администратора не поставить).
Версия Emscripten — та же, что приносит workload .NET 11: он линкует движок с Mono в один модуль. Порт `emdawnwebgpu`
Emscripten SDK скачивает при первой сборке плеера; кэш Emscripten у workload заморожен, поэтому `players.ps1` линкует
плеер с .NET с копией этого кэша в `rust\.dotnet\emcache` (около 400 МБ) и кладёт туда порт. Оба скрипта скачивают
около 1,5 ГБ; для `web-mt` `players.ps1` сам проверяет и при необходимости доустанавливает nightly Rust (`rust-src`)
и workload `wasm-experimental` (`fetch-dotnet-wasm.ps1 -Threads`):

```bat
powershell -ExecutionPolicy Bypass -File scripts\fetch-emsdk.ps1        rem Emscripten SDK в rust\.emsdk
powershell -ExecutionPolicy Bypass -File scripts\fetch-dotnet-wasm.ps1  rem .NET SDK + wasm-tools в rust\.dotnet
scripts\player-web.cmd                                                 rem собирает players\web\ и players\web-mt\ (или -Players web,web-mt в build-release.cmd)
```

Ограничения: браузер не ждёт GPU, поэтому `ComputeBuffer.GetData` бросает исключение — буферы читает
`AsyncGPUReadback` (см. SCRIPTING.md); `ScreenCapture.CaptureScreenshot` пишет файл через кадр-другой после
запроса. Шейдеры, которых нет в сборке, не компилируются: WGSL для WebGPU и GLSL ES для WebGL 2 делает редактор при сборке игры. На WebGL 2
вдобавок нет теней, пробников отражений, compute-шейдеров (`SystemInfo.supportsComputeShaders` — false) и VFX Graph,
а первая сборка программы с освещением занимает несколько секунд (ANGLE на Intel UHD — 5–7 с). Нет HTTP-запросов, геймпадов и буфера обмена; потоков нет — задачи (Jobs) и декодирование звука идут на основном потоке. Скрипты выполняет интерпретатор
(без AOT), они не могут вызывать нативный код (`DllImport`, `[UnmanagedCallersOnly]`), сборки не выгружаются.
Библиотека классов .NET обрезается по членам через `ILLink` (кроме `coreAssembly`, чтобы сохранить токены icall; на демо-проекте `B3Smoke` `_framework` уменьшился с 12,73 до 10,19 МиБ, а сборки `.wasm.z` — с 5,41 до 2,88 МиБ, −46,7 %); без локальных инструментов или при `ZENGINE_WEB_IL_TRIM=0` работает откат на обрезку по графу сборок. Исключения wasm —
стандартные (`exnref`, как у Mono в .NET 11): нужен Chrome или Edge 137+, Firefox 131+, Safari 18.4+.

## Профили cargo

Профили cargo (`rust\Cargo.toml`, линкер — `rust\.cargo\config.toml`):

| Профиль | Для чего | Настройки |
|---|---|---|
| `dev` (`cargo build`) | повседневная разработка | свои крейты `opt-level = 1`, горячие зависимости (`rapier*`/`parry*`/`nalgebra`/`image`/`flate2`/`miniz_oxide`/`zlib-rs`/`symphonia*`/`ab_glyph`) — `opt-level = 3`, холодные (`schemars`/`ureq*`/`rustls`/`zip`/`kurbo`/`svgtypes`/`simplecss`/`usvg`/`resvg`/`tiny-skia*`/`zopfli`/`clap_*`/`notify`/`gilrs`/`winit`/`rfd`/`ash`/`windows*`) — `opt-level = 0`, остальные — `opt-level = 1`; отладочная информация — только номера строк в крейтах ZEngine (`debug = false` для сторонних зависимостей) |
| `test-fast` (`--profile test-fast`) | ускоренный прогон CPU-тяжёлых тестов (например `zengine-model`) | наследует `dev`, но компилирует свои крейты с `opt-level = 2` |
| `release` (`--release`) | редактор и `zengine` в `dist.ps1`, бенчмарки, тесты в release | обычный release без LTO, `debug = "line-tables-only"` для своих крейтов (`debug = false` для сторонних зависимостей), холодные `schemars`/`clap_*` с `opt-level = 0` |
| `dist` (`--profile dist`) | плеер в `scripts\dist.ps1 -Config Release` и `players.ps1` (он уходит в игры) | fat LTO (с `codegen-units` по умолчанию, чтобы зависимости собирались параллельно), `strip = "symbols"`, `panic = "abort"` (`zengine-player.exe` 28,82 → 21,99 МБ, −23,7 %): на 5–25% быстрее release |
| `dist-thin` (`--profile dist-thin`) | плеер в `dist.ps1 -Fast` | thin LTO, `strip = "symbols"`, `panic = "abort"`: линкуется в 2–3 раза быстрее fat, плеер на 1–9% медленнее fat |

На Windows линкует `rust-lld` из тулчейна (быстрее `link.exe`). Чтобы пройти крейт отладчиком без «optimized out»,
временно добавьте `[profile.dev.package.<крейт>]` с `opt-level = 0` и `debug = "full"`.

Для подрезки накопившихся старых артефактов в `rust\target` (`incremental`, устаревшие хэши `build/<pkg>/<hash>` и legacy `deps` по профилям `debug`/`release`/`dist`/`dist-thin`)
есть скрипт `scripts\prune-target.ps1` (поддерживает `-DryRun`, `-MaxAgeDays` по умолчанию 7 дней, `-KeepLatest` по умолчанию 2, `-Profiles` и `-IncludeCrossTargets`). При желании
ускорить холодные пересборки между сессиями можно подключить `sccache` через переменную `RUSTC_WRAPPER=sccache`.

## Версии

**Версию Rust** для запуска команд из корня и из `rust/` задают [rust-toolchain.toml](../rust-toolchain.toml)
и [rust/rust-toolchain.toml](../rust/rust-toolchain.toml). При обновлении меняйте `channel` в обоих файлах
и `rust-version` в `[workspace.package]` файла [rust/Cargo.toml](../rust/Cargo.toml). Все крейты наследуют
этот минимум. Проверьте `rustc -V` из обоих каталогов и повторите [тесты](#тесты), включая кросс-проверки
Linux и Web. Для многопоточного плеера web-mt скрипт `players.ps1` отдельно выбирает nightly с `rust-src`.

**Версия движка** одна на всё: `version` в `[workspace.package]` файла `rust/Cargo.toml`. Из неё берут значение все
крейты, редактор (окно, `ProjectSettings/ProjectVersion.json`, поле `zengine` в `package.json` пакетов), `zengine` и
`ZEngine.dll` (`versionDefines` в `.asmdef`, отчёт тестов; `ZEngine.csproj` читает `Cargo.toml` сам, версия сборки
.NET остаётся 1.0.0.0 — на неё ссылаются скомпилированные скрипты). Меняется вручную на вехах: поправить строку,
собрать и закоммитить вместе с `rust/Cargo.lock`. Проект, открытый редактором с новой версией, получает её в
`ProjectVersion.json`, а редакторы старее предупреждают, что проект сохранён более новой, — поэтому на каждой сборке
версию не меняют.

**Номер сборки** выставляется сам: `0.6.0 (build 533, 35c14f2, 2026-11-30)` — число коммитов, коммит и его дата
(`rust/build-support/exe_info.rs`, читает git). `35c14f2+dirty` — `dist.ps1`, `players.ps1` и `build-linux.sh` увидели
незакоммиченные изменения в `rust/`, `assets/`, `managed/` или `packages/`; обычный `cargo build` этой пометки не ставит. Без git номер —
`unknown`. Где смотреть: `zengine version` (поле `build`), заставка и меню Help редактора, первая строка лога и
крэш-репорты редактора и плеера, `editor.status` и `player.status`, а на Windows — свойства exe («Подробно»:
версия файла `0.6.0.533`, версия продукта `0.6.0+533.35c14f2`).

**Пакеты** (`packages/<имя>/<версия>`) версионируются каждый сам: новая версия — только когда меняется содержимое
пакета. Версия игры в настройках проекта к движку не относится.

## Тесты

Тесты (бывшие smoke-тесты C++ — интеграционные тесты крейтов; тестам скриптинга нужен .NET SDK, они сами
собирают `managed\`):

```bat
cd rust
cargo nextest run --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

`cargo nextest` (`cargo install cargo-nextest --locked`) запускает каждый тест в своём процессе и все бинарники сразу:
45–71 с против 125–144 с у `cargo test --workspace`, который идёт по бинарникам по очереди. Его настройки —
`rust/.config/nextest.toml`: ZEngine.dll для тестов скриптинга собирается один раз (`tools/nextest/managed.py`, нужен
`python`), долгие тесты стартуют первыми, тесты, которым нельзя идти параллельно, собраны в группы. `cargo test`
по-прежнему работает, в том числе для одного теста или фильтра.

Интеграционные тесты крейта собраны в один исполняемый файл `tests/it/main.rs`, файлы `tests/it/*.rs` — его модули:
так крейт и его зависимости линкуются один раз, а не на каждый файл (exe с PDB — сотни МБ). Новый файл тестов
кладите в `tests/it/` и добавляйте `mod` в `main.rs`: без него файл не компилируется и его тесты молча не
запускаются, а файл прямо в `tests/` cargo соберёт отдельным exe. Отдельными остаются тесты, запускающие CoreCLR (он
стартует один раз на процесс): `bench_micro` (исключён из дефолтного `nextest`, запускается через профиль `bench` или `cargo test`), `bridge_assemblies`, `bridge_editor_api`, `bridge_scripting`, `bridge_services`,
`bridge_entities`, `scripting` в `zengine-engine`, `scripting_tools` в `zengine-editor`, `runtime` и `runtime_lifecycle` в `zengine-script`.
Один модуль: `cargo test -p zengine-render --test it shaders::`.

## Бенчмарки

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
