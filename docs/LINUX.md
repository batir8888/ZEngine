# Prism Engine на Linux

Редактор, плеер и тесты собираются и под Linux (x86-64). Рендер на Linux идёт через **Vulkan 1.3**; HLSL‑шейдеры
компилируются в SPIR‑V компилятором **DXC** во время работы. Из редактора можно собирать игры под Linux
(**File > Build Settings > Platform > Linux x64**).

> Статус: порт написан и проверен *сборкой* (весь код компилируется и линкуется под `x86_64-linux-gnu`), но на
> реальной Linux‑машине пока не запускался. Ожидайте доводки на первых запусках — особенно в Vulkan‑бэкенде
> (`engine/src/gpu`) и HLSL → SPIR‑V.

## Что нужно

| Компонент | Зачем | Пакеты (Debian/Ubuntu) |
|---|---|---|
| Компилятор C++20 + CMake ≥ 3.24 + Ninja | сборка | `build-essential cmake ninja-build` |
| .NET 10 SDK | скрипты (C#/CoreCLR), Roslyn в редакторе | с <https://dotnet.microsoft.com/download> |
| X11/Wayland dev‑пакеты | SDL3 (окна, ввод) собирается из исходников | `libx11-dev libxext-dev libxcursor-dev libxi-dev libxrandr-dev libxss-dev libxkbcommon-dev libwayland-dev libdecor-0-dev libdbus-1-dev libudev-dev libasound2-dev` |
| Vulkan 1.3 драйвер | рендер | Mesa ≥ 22.3 (RADV/ANV) или NVIDIA ≥ 525; `libvulkan1` |
| libcurl | HTTP/HTTPS (WebRequest, пакеты) | `libcurl4` (подгружается во время работы) |
| xdg-desktop-portal / zenity | диалоги выбора файлов | любой DE, либо `zenity` |

SDL3, Vulkan‑headers и DXC скачиваются на этапе `cmake` (FetchContent), как Box3D и остальное.
Если в системе есть SDL3 ≥ 3.2 (`find_package(SDL3)`), используется он.

## Сборка

```bash
cmake -S . -B build/Release -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build/Release
ctest --test-dir build/Release        # смоук‑тесты
```

Результат лежит в `build/Release/bin`: `prism_editor`, `prism_player`, `managed/`, `fonts/`, `packages/`,
`dxc/` (компилятор шейдеров). `cmake --install build/Release --prefix dist` собирает переносимую папку.

Скрипт‑обёртка: `scripts/build.sh [Release|Debug] [target]` (аналог `scripts\build.cmd`).

## Как это устроено

* **Окно и ввод** — SDL3 (`engine/src/PlatformSDL.cpp`). События превращаются в те же сообщения в стиле Win32
  (`prism/WinCompat.h`), поэтому код ввода, горячие клавиши и UI редактора общие с Windows. Коды клавиш
  движка — виртуальные коды Windows.
* **Рендер** — `Renderer.cpp` общий для обеих платформ и написан против Direct3D 11. На Linux его вызовы D3D11
  выполняет небольшая реализация поверх Vulkan (`engine/src/gpu`): состояние immediate‑контекста, барьеры и
  раскладки образов, пайплайны и дескрипторы, переименование динамических буферов. Заголовки‑заглушки
  `engine/src/gpu/shim` подменяют `d3d11_1.h`, `dxgi1_6.h`, `d3dcompiler.h`.
* **Шейдеры** — `D3DCompile` на Linux запускает `dxc -spirv`; регистры `b#/t#/s#/u#` отображаются в один
  набор биндингов (`gpu/spirv.h`). Кэш SPIR‑V лежит в `~/.cache/PrismEngine/ShaderCache`.
  Путь к компилятору: `PRISM_DXC`, затем `<exe>/dxc/bin/dxc`, затем `PATH`.
* **Окно редактора** — заголовок рисует оконный менеджер (кнопок свернуть/развернуть/закрыть в UI Toolkit нет).
* **Файлы** — диалоги выбора через SDL (портал или zenity), «Корзина» по спецификации freedesktop.org
  (`~/.local/share/Trash`), настройки в `~/.config/PrismEngine`, проекты по умолчанию в `~/Documents/Prism Projects`.
* **IDE** — Rider (`rider`, Toolbox) и VS Code (`code`); иначе `xdg-open`.

## Переменные окружения

| Переменная | Назначение |
|---|---|
| `PRISM_DXC` | путь к `dxc` |
| `PRISM_GPU` | часть имени GPU, который выбрать (иначе — дискретный) |
| `PRISM_VK_VALIDATION=1` | включить слой валидации Vulkan |
| `DOTNET_ROOT` | где искать .NET (если нестандартно) |

## Сборка игры под Linux

1. Откройте **File > Build Settings**, платформа **Linux x64**.
2. На Linux плеер берётся рядом с редактором. На Windows нужен Linux‑плеер: соберите движок на Linux и
   скопируйте `prism_player` и папку `dxc/` в `<папка редактора>/Players/linux-x64/`.
3. Результат: папка с `<Игра>` (исполняемый файл без расширения), `managed/`, `Assets/`, `dxc/`. При сборке
   из Windows добавляется `<Игра>.sh`, который выставляет права на исполнение и запускает игру.

Скриптовые символы: `PRISM_STANDALONE_LINUX` (вместо `PRISM_STANDALONE_WIN`), платформа asmdef —
`LinuxStandalone64`.

## Известные ограничения

* Только x86‑64 (DXC для aarch64 не поставляется).
* Нет мультисэмплинга, geometry/tessellation‑шейдеров, typed buffers (`Buffer<T>`) — как и в D3D11‑подмножестве
  рендерера.
* Окно Wayland: захват курсора и перетаскивание файлов зависят от композитора.
* Windows‑специфичные возможности (интеграция с Visual Studio через COM, пользовательская рамка окна) на Linux
  отсутствуют.
