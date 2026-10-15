# Prism Engine

Редактор и рантайм интерактивных 3D‑приложений, реализованный по функциональному ТЗ ([docs/TZ.md](docs/TZ.md)).

| Слой | Технология |
|---|---|
| Ядро движка, рендеринг, физика, аудио, редактор | **C++20**, Direct3D 11 (Windows) / Vulkan (Linux), собственный UI Toolkit (редактор) |
| Скриптинг | **C# 14 на .NET 10 / CoreCLR** (Mono не используется), компиляция Roslyn прямо в редакторе |
| Физика | Box3D (Erin Catto) |
| Звук | miniaudio |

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
* **Графика и контент**: импорт glTF/GLB со скелетной анимацией, частицы, спрайты и 2D‑режим, постобработка (HDR,
  bloom, тонмаппинг), прозрачные и cutout‑материалы, шрифты TTF.
* **Сервисы игры**: PlayerPrefs, геймпад (XInput), курсор, отладочные линии, ограничение частоты кадров.
* **Ассеты**: GUID в `.meta`, импорт PNG/JPG/BMP/TGA (настройки импорта: тип, sRGB, mip‑карты, wrap, фильтрация,
  максимальный размер, сжатие BC1/BC3), OBJ, WAV/MP3/FLAC, материалы `.mat`. Результаты импорта текстур и OBJ
  кэшируются в `Library/Imported` (попадают в сборку игры); текстуры и аудио сцены декодируются параллельно при её загрузке.
* **Скрипты на C# 14**: `MonoBehaviour` с `Awake/OnEnable/Start/Update/LateUpdate/FixedUpdate/OnDisable/OnDestroy`,
  `OnCollisionEnter/Exit`, `OnTriggerEnter/Exit`, корутины, сериализуемые поля в Inspector (включая массивы,
  `List<T>` и вложенные `[Serializable]` типы), горячая перезагрузка.
* **Рендеринг**: прямой (forward) конвейер, Blinn‑Phong, направленный/точечный/прожекторный свет, тени от
  направленного света с PCF, текстуры с mip‑уровнями, небо, линейное освещение + sRGB.
* **Сборка**: «Build Player» собирает автономную папку игры (`<Игра>.exe`, `managed/`, `Assets/`, скрипты в
  `Assembly-CSharp.dll`; Roslyn в игру не попадает).
* **Тесты проекта**: атрибуты `[Test]`/`[TestCase]`/`[PrismTest]`, async‑тесты, LogAssert, замеры производительности,
  окно Test Runner (Edit/Play Mode), запуск из командной строки с отчётом NUnit XML.
* **Автоматизация**: `--build`, `--create-project`, `--run-tests`, `--test-script` (скриптовый UI‑драйвер), `--headless` (плеер и
  редактор: окно не показывается, рендер во внеэкранный буфер).

## Требования

* Windows 10/11 x64, GPU с Direct3D 11
* Visual Studio 2022/2026 с компонентом «Разработка классических приложений на C++» (MSVC, CMake, Ninja)
* Linux x86-64 (редактор, плеер, сборка игр под Linux): GPU с Vulkan 1.3, GCC/Clang, CMake, Ninja — см.
  [docs/LINUX.md](docs/LINUX.md)
* .NET 10 SDK
* Доступ в интернет при первой конфигурации (скачиваются Box3D, nlohmann/json, stb, miniaudio, пакет Roslyn)

## Сборка

```bat
scripts\build.cmd Release        rem или Debug
```

Скрипт сам поднимает среду MSVC, конфигурирует CMake (Ninja) и собирает всё, включая управляемый слой.
Результат: `build\Release\bin\prism_editor.exe`, `prism_player.exe`, `managed\`.

Тесты:

```bat
cd build\Release\bin
prism_smoke.exe          rem математика, сцена, сериализация, рендеринг
prism_anim_smoke.exe     rem кривые, клипы, контроллер анимации
prism_model_smoke.exe    rem импорт glTF, скиннинг, анимация костей (проверка по изображению)
prism_particles_smoke.exe rem частицы, спрайты, постобработка
prism_ui_smoke.exe       rem раскладка UI, текст, рендеринг канваса, указатель
prism_prefab_smoke.exe   rem экземпляры префабов, переопределения, Apply/Revert
prism_physics_smoke.exe  rem слои, запросы, контроллер персонажа, суставы, mesh‑коллайдер
prism_script_smoke.exe   rem CoreCLR, Roslyn, play‑режим, физика, аудио, Animator/UI из C#, горячая перезагрузка
prism_asm_smoke.exe      rem .asmdef, перезагрузка скриптов в Play, стеки вызовов в логе
prism_testfw_smoke.exe   rem тестовый фреймворк: Edit/Play Mode, отчёт NUnit XML
ctest --test-dir build\Release   rem то же одним запуском
```

Установка в переносимую папку: `cmake --install build\Release --prefix dist`.
Для поставочной сборки можно включить оптимизацию при компоновке: `-DPRISM_LTO=ON` (сборка заметно дольше).
Управляемый слой (PrismEngine.dll и Roslyn) по умолчанию прекомпилируется ReadyToRun — редактор стартует и впервые
компилирует скрипты быстрее; `-DPRISM_MANAGED_R2R=OFF` даёт обычную IL-сборку (быстрее собирается).

Бенчмарки:

```bat
scripts\bench.cmd before              rem полный прогон → build\bench\before\*.json (quick вторым аргументом — короткий)
python tools\bench\compare.py build\bench\before build\bench\after
```

Набор генерирует проект со стресс-сценами (`prism_bench_gen`), собирает плеер и меряет кадры плеера и редактора
в headless-режиме, без окна и swap chain (`--headless --bench out.json [--warmup N] [--frames N]`: перцентили, треки профайлера CPU/GPU, draw calls, аллокации C#,
время старта и загрузки сцены), а также микробенчмарки подсистем (`prism_bench_micro`). GPU-треки — время между
таймстемпами прохода, в CPU-bound кадре они включают простой GPU.

## Запуск

```bat
prism_editor.exe                                  rem стартовый экран: новый / открыть проект
prism_editor.exe --project C:\Games\MyGame        rem открыть проект
prism_editor.exe --create-project C:\Games\New    rem создать проект из шаблона (без окна)
prism_editor.exe --project C:\Games\MyGame --build C:\Games\MyGame\Build\Win64   rem собрать плеер (CI)
prism_player.exe --project C:\Games\MyGame        rem запустить проект без редактора
```

Горячие клавиши: `Q/W/E/R` инструменты, `F` — к выделенному, `H` — скрыть/показать выделенное в Scene view, `Ctrl+Z/Y` undo/redo, `Ctrl+D` дублировать,
`Del` удалить, `Ctrl+S` сохранить, `Ctrl+P` Play, `Ctrl/Shift+клик` — множественное выделение. Камера сцены: ПКМ+WASD/QE — полёт, СКМ — панорама,
Alt+ЛКМ — орбита, колесо — приближение.

## Структура репозитория

```
engine/    ядро (C++): сцена, ассеты, рендерер, физика, аудио, хостинг CoreCLR, мост «нативный ↔ C#»
managed/   PrismEngine.dll — API скриптов, загрузчик сборок, Roslyn-компилятор (C# 14 / .NET 10)
editor/    приложение-редактор (UI Toolkit)
player/    автономный плеер
tests/     smoke-тесты (CTest)
docs/      ТЗ, архитектура, справочник по скриптам, матрица покрытия
```

Подробнее: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/SCRIPTING.md](docs/SCRIPTING.md).
