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

## Fedora: пошаговая инструкция

Проверено по составу пакетов Fedora 41–43 (x86‑64, Wayland или X11). Команды выполняются в обычной консоли.

**1. Инструменты сборки**

```bash
sudo dnf install -y git gcc gcc-c++ cmake ninja-build pkgconf-pkg-config python3 xdg-utils zenity
```

**2. .NET 10 SDK** (скрипты на C#, Roslyn в редакторе)

```bash
sudo dnf install -y dotnet-sdk-10.0
dotnet --version        # 10.x
```

Если пакета `dotnet-sdk-10.0` в вашей версии Fedora ещё нет — поставьте SDK скриптом Microsoft:

```bash
curl -sSL https://dot.net/v1/dotnet-install.sh -o dotnet-install.sh
bash dotnet-install.sh --channel 10.0
export DOTNET_ROOT="$HOME/.dotnet"
export PATH="$PATH:$DOTNET_ROOT"
```

(`DOTNET_ROOT` и `PATH` добавьте в `~/.bashrc`, иначе редактор не найдёт среду выполнения .NET.)

**3. Библиотеки для SDL3 (окна, ввод, звук)** — SDL собирается из исходников при первом `cmake`:

```bash
sudo dnf install -y libX11-devel libXext-devel libXcursor-devel libXi-devel libXrandr-devel libXfixes-devel \
  libXScrnSaver-devel libXtst-devel libxkbcommon-devel wayland-devel wayland-protocols-devel libdecor-devel \
  dbus-devel systemd-devel alsa-lib-devel pulseaudio-libs-devel pipewire-devel \
  mesa-libEGL-devel mesa-libGL-devel mesa-libgbm-devel libdrm-devel
```

**4. Vulkan и сеть**

```bash
sudo dnf install -y vulkan-loader mesa-vulkan-drivers vulkan-tools libcurl
vulkaninfo --summary    # должен показать устройство с Vulkan 1.3 или новее
```

* NVIDIA: драйвер из RPM Fusion (`akmod-nvidia`, версия ≥ 525); `vulkan-loader` ставится тот же.
* Старые GPU без Vulkan 1.3 не поддерживаются: рендер использует dynamic rendering и synchronization2.

**5. Сборка**

```bash
git clone <адрес репозитория> PrismEngine && cd PrismEngine
git checkout main            # порт Linux уже в main
scripts/build.sh Release     # первая конфигурация скачивает SDL3, Box3D/2D, Yoga, DXC и Vulkan‑headers
ctest --test-dir build/Release --output-on-failure     # смоук‑тесты (по желанию)
```

Первая сборка занимает 10–20 минут (SDL3 и физика собираются из исходников), повторные — секунды.

**6. Запуск**

```bash
build/Release/bin/prism_editor                       # редактор
build/Release/bin/prism_editor --project <папка>     # открыть проект
build/Release/bin/prism_player --project <папка>     # игра без редактора
```

Переносимая папка: `cmake --install build/Release --prefix dist`, запуск `dist/prism_editor`.

**Если что‑то не работает**

| Симптом | Причина / что сделать |
|---|---|
| `cmake`: «SDL could not find X11 or Wayland development libraries» | не поставлены пакеты из шага 3 |
| `cmake`: «nethost not found» | не найден .NET SDK: проверьте `dotnet --info`, при установке в `~/.dotnet` задайте `DOTNET_ROOT` |
| «hostfxr not found. Is the .NET 10 runtime installed?» при запуске | то же: `export DOTNET_ROOT=...` перед запуском |
| «Vulkan: no Vulkan 1.3 device …» | проверьте `vulkaninfo --summary`; для конкретной карты `PRISM_GPU=<часть имени>` |
| «dxc failed» / шейдеры не компилируются | `dxc` берётся из `build/Release/bin/dxc/bin/dxc`; можно указать `PRISM_DXC=/путь/к/dxc` |
| чёрное окно / падения в рендере | запустите с `PRISM_VK_VALIDATION=1` (нужен пакет `vulkan-validation-layers`) и пришлите вывод |
| нет диалога выбора файла | установите `zenity` или `xdg-desktop-portal-gtk` / `xdg-desktop-portal-kde` |

SELinux на Fedora не мешает: редактор не открывает сетевых портов и пишет только в папку проекта, `~/.config/PrismEngine`
и `~/.cache/PrismEngine`.

## Сборка (кратко, любой дистрибутив)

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
