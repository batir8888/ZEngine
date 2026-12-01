# ZEngine: инструкции для агентов

ZEngine — редактор и рантайм интерактивных 3D/2D-приложений с API скриптов в духе Unity (ТЗ — `docs/TZ.md`,
покрытие — `docs/COVERAGE.md`). Движок, редактор, плеер и CLI написаны на Rust (cargo-воркспейс `rust/`, тулчейн
1.100.0), рендер — свои D3D12 и Vulkan на Windows, свой Vulkan на Linux (HLSL → DXC → DXIL и SPIR-V), свои WebGPU и WebGL 2 в вебе (SPIR-V переводит naga при сборке игры), физика Rapier, звук cpal + symphonia. Скрипты на
C# 15 / .NET 11: CoreCLR через hostfxr, компиляция Roslyn (`managed/ZEngine`). Прежняя C++-версия есть только в
ветке `cpp-deprecated`. Движок переименован из Prism в ZEngine, папка репозитория по-прежнему `PrismEngine`;
оставшиеся строки с `PrismEngine` (например, в `zengine-script/tests/it/solution.rs`) не трогать. Основная
платформа — Windows; Linux собирается и проверен запуском на одной машине (2026-11-25, Wayland/XWayland, Vulkan,
`docs/BUILD.md`), но пока не основная.

С пользователем общаться по-русски. Удалённый репозиторий: `origin` (gitflic), ветка `main`. В конце сессии
законченную и проверенную работу (тесты, clippy, rustfmt) коммитить и пушить в `main`, не спрашивая; в отчёте
написать, что ушло. Упавшие проверки не пушить, а сообщать о них. Force push — только по просьбе пользователя.

## Одна рабочая копия, сессии договариваются между собой

Работает ровно одна рабочая копия: основной чекаут `C:\Users\arvin\source\PrismEngine`. Каждая копия собирает
свой `rust/target` на 10–30 ГБ (worktree одной сессии доходил до 33 ГБ), поэтому:

- **Не создавать git worktree**: ни `git worktree add`, ни EnterWorktree, ни агентов с `isolation: "worktree"`.
  Новые сессии запускать в основном чекауте: `use_worktree: false`, а в приложении — без worktree.
- Если сессия всё же оказалась в worktree, сначала сказать об этом пользователю и ничего там не собирать.
- Старый коммит понадобился отдельной копией (A/B-бенчмарк, бисекция) — только с разрешения пользователя.
  Временную копию удалить сразу после замера: сначала `cargo clean` в ней (у target длинные пути), потом
  `git worktree remove`.
- **Не переключать ветки** (`git checkout <ветка>`, `git switch`) в общем чекауте: это меняет файлы под всеми
  сессиями. Коммиты идут в `main`.

Параллельные сессии работают в одних и тех же файлах, поэтому договариваются, а не изолируются:

- Перед работой: `git status` и список других сессий (`list_sessions` / ListAgents). Тем, кто работает в
  репозитории, написать (`send_message` / SendMessage), какие крейты и файлы берёте; спорные места решать
  сообщениями, а не правкой чужих файлов.
- Чужие незакоммиченные правки не трогать. Не делать `git stash`, `git checkout -- .`, `git reset --hard`,
  `git add -A`. Коммитить только свои файлы и ханки (`git add <пути>`), перед коммитом сверить `git status`
  со своими правками.
- Сборку ломает чужая недоделанная правка — написать её сессии и подождать, а не чинить и не откатывать самому.
  Нет ответа — спросить пользователя.
- `cargo clean` и долгие прогоны (полные тесты, `scripts\bench.cmd`) — только предупредив остальных; бенчмарки
  не гонять, пока другая сессия собирает (замеры плывут на 30 % и больше).
- Процессы останавливать только по PID (`taskkill //PID <pid> //F`, `zengine editor stop`) и никогда по имени
  образа: так убиваются редакторы других сессий и самого пользователя.

## Устройство репозитория

| Путь | Что там |
|---|---|
| `rust/crates/zengine-core`, `-math`, `-platform` | базовые типы, GUID, JSON, логи; математика (левосторонняя, Y вверх, `v * M`); окно, ввод, задачи, HTTP, крэш-репорты |
| `zengine-scene`, `-assets`, `-project` | GameObject/Component/Transform и JSON сцен; база ассетов, импорт, префабы; формат проекта, блокировка редактора, VCS |
| `zengine-render`, `-gi-data`, `-gi`, `-gi-gpu`, `-ui`, `-anim` | рендер (свои D3D12, Vulkan, WebGPU и WebGL 2); общие форматы/BVH/небо GI (`-gi-data`), оркестрация/развёртка лайтмап (`-gi`) и GPU-запекание (`-gi-gpu`, только редактор и CLI); Canvas UI и UI Toolkit (UXML/USS); клипы, Animator, glTF/FBX |
| `zengine-physics`, `-audio`, `-nav`, `-tilemap` | Rapier 3D/2D; звук; навигация; тайлмапы |
| `zengine-cloth` | ткань, волосы и jiggle-кости (компонент `Cloth`): свой решатель частиц |
| `zengine-script`, `-engine` | хостинг .NET и система скриптов; рантайм: настройки, сцена, Play, мост C# ↔ движок |
| `zengine-editor`, `-player`, `-cli`, `-remote` | редактор; плеер; CLI `zengine` для разработчиков и агентов; сервер управления (JSON-RPC) |
| `zengine-bench` | генератор проекта для бенчмарков (`zengine-bench-gen`) |
| `managed/ZEngine`, `managed/ZEngine.Web`, `managed/ZEngine.Tests` | ZEngine.dll: API скриптов, загрузчик сборок, Roslyn; хост .NET веб-плеера (Mono browser-wasm + движок); автономные unit-тесты C# (`dotnet test`, без нативного движка) |
| `packages/`, `assets/` | встроенные пакеты `com.zengine.*`; шрифт по умолчанию, логотип и иконки |
| `scripts/`, `tools/` | DXC, `dist.ps1` (обёртки `build-fast.cmd`, `build-release.cmd`), `players.ps1` (`player-windows.cmd`, `player-linux.cmd`, `player-web.cmd`), `bench.cmd`, `build-linux.sh`; генератор справки API, сравнение бенчмарков, логотип |
| `docs/` | ТЗ, архитектура, скрипты, CLI, покрытие, пробелы API, бэклог, заметки о переносе на Rust |

`dist/` и `rust/target/` — результаты сборки, в git не входят.

## Бэклог

`docs/BACKLOG.md` — известные ограничения движка, крупные задачи и решения пользователя по ним.

- Перед крупной работой (архитектура, рендер, мост C#, форматы файлов, API) прочитать бэклог: где его решения
  расходятся с ТЗ, верны решения. Сейчас это значит: паритет API с Unity — не цель (`docs/API_GAP.md` — справочник,
  а не план), совместимость с C++-версией не держим, wgpu ушёл, naga остался только в инструменте сборки игры.
- Пункт со статусом «направление» не начинать без плана, согласованного с пользователем.
- Нашли ограничение или отложили работу — добавить пункт с фактами (файл, функция, замер). Закрыли пункт — удалить
  его в том же коммите.

## Сборка и проверка

Из `rust/`:

```bat
cargo build --release
cargo nextest run --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p zengine-render --test it shaders::
```

- Clippy и `cargo fmt --all -- --check` сейчас чистые — так и держать. Единый скрипт проверок:
  `scripts\check.cmd` (`-Fast`, `-Vulkan`, `-Wasm`, `-Linux`, `-All`, `-Strict`).
- Веб-бэкенды `zengine-render` (`webgpu.rs`, `webgl.rs`) под `#[cfg(target_os = "emscripten")]` собираются только для веба. После правок
  рендера проверять их через `scripts\check.cmd -Wasm -SkipTests` (или `cargo check -p zengine-player --target wasm32-unknown-emscripten` с `EMSDK` из `rust/.emsdk`). Linux собирает свой Vulkan без D3D12: кросс-проверка
  `scripts\check.cmd -Linux -SkipTests` (`cargo-zigbuild` + zig + заглушки link для libudev и alsa). `Gpu` есть только в вебе; D3D12 — под
  `#[cfg(windows)]`.
- DXC с SPIR-V кладёт в `rust/.dxc` скрипт `scripts\fetch-dxc.ps1` (или путь в `ZENGINE_DXC`); без него GPU-тесты
  шейдеров падают. Тестам своего Vulkan (`vulkan::`) нужен слой проверки из Vulkan SDK (`winget install
  KhronosGroup.VulkanSDK`), без него они пишут SKIP (`ZENGINE_STRICT_TESTS=1` / `-Strict` превращает SKIP в падение). Рендерер для D3D12, Vulkan, WebGPU и WebGL 2 — один обобщённый модуль (`renderer/own`, параметризованный `OwnBackend`);
  после правок в нём прогонять тесты и на Vulkan: `scripts\check.cmd -Vulkan -SkipTests` (`ZENGINE_OWN_BACKEND=vulkan ZENGINE_VULKAN_DEBUG=1 ZENGINE_VULKAN_STRICT=1` — любая ошибка слоя валидации роняет тест). Тестам скриптинга нужен .NET 11 SDK, `managed` они собирают сами. Редактору и плееру из
  `rust/target` путь к управляемому слою задаёт `ZENGINE_MANAGED_DIR`; без него live-тесты `zengine-cli` пишут SKIP.
- **Тесты.** Интеграционные тесты крейта — один бинарник `tests/it/main.rs`, файлы `tests/it/*.rs` — его модули.
  Новый файл класть в `tests/it/` и добавлять `mod` в `main.rs`: без `mod` его тесты молча не запускаются.
  Отдельными бинарниками остаются только тесты, запускающие CoreCLR (он стартует один раз на процесс): `bench_micro`,
  `bridge_assemblies`, `bridge_scripting`, `bridge_services`, `bridge_entities`, `scripting` (engine),
  `scripting_tools` (editor), `runtime` (script). Три `bridge_*` с общим началом в `tests/bridge/mod.rs` — бывший
  один тест на 24 с, разделённый по темам, чтобы nextest гонял их рядом (8, 8 и 3 с в одиночку).
- **nextest.** Полный прогон — `cargo nextest run --workspace` (`cargo install cargo-nextest --locked`): каждый тест в
  своём процессе, все бинарники сразу. 2026-11-23 на ноутбуке с 16 потоками: `cargo test --workspace`, который
  запускает бинарники по очереди, — 125–144 с, nextest — 45–71 с (сильно зависит от того, прогрет ли ноутбук: под
  полной нагрузкой он сбрасывает частоты, и тесты CoreCLR растягиваются в 3–4 раза). Заодно не падает
  `console_filters` из-за общего лога. Настройки в `rust/.config/nextest.toml`: setup-скрипт
  `tools/nextest/managed.py` один раз собирает ZEngine.dll и даёт `ZENGINE_MANAGED_DIR` только CoreCLR-тестам и
  `server::` плеера; самые долгие тесты стартуют первыми; `auto_lighting::` и `live::` идут по одному (их мьютексы
  действуют только внутри процесса). Тесты бегут на полностью занятом процессоре: проверка вида «успел ли второй
  поток» должна переживать такую нагрузку. `cargo test` для отдельных тестов и фильтров работает как раньше.
- **Профили.** `dev`: свои крейты `opt-level = 1`, зависимости `3`, отладочная информация — только номера строк.
  `release` — для бенчмарков и тестов в release. `scripts\dist.ps1` параллельно собирает плеер в `dist` (fat LTO,
  он уходит в игры) и редактор с `zengine` в `dist-thin` (thin LTO); `-Fast` — всё в `dist-thin`.
- **Форматирование.** `rust/rustfmt.toml`, ширина 120. `cargo fmt --all -- --check` чистый; при наличии чужих
  незакоммиченных файлов форматировать `rustfmt --edition 2024` только свои файлы.
- **Бенчмарки.** `scripts\bench.cmd <метка>` (headless), сравнение — `python tools\bench\compare.py`. Один прогон
  плавает на 30 %: сравнивать чередующимися прогонами A/B и медианами. Другой профиль — `ZENGINE_BENCH_PROFILE=dist`. Замеры идут на своём D3D12 (с 2026-11-09, старые метки были на wgpu и с ними не сравниваются); `WGPU_BACKEND` на Windows не действует.
- **Версии** (`docs/BUILD.md`, «Версии»). Версия движка — только `version` в `rust/Cargo.toml`, других номеров не
  заводить; поднимает её пользователь на вехах, а не сессия по своей инициативе. Номер сборки берётся из git сам.
  Изменили содержимое пакета в `packages/` — выпустите его новую версию.
- **Место на диске.** Cargo target не чистит; изредка нужен `cargo clean` (предупредив сессии), после упаковки —
  `cargo clean --profile dist` и `--profile dist-thin`. `zengine-shader-web`, `zengine-basisu-encode` и `zengine-build`
  вынесены в отдельные крейты, поэтому `-p ...` и `--workspace` делят общие зависимости, а коммит не пересобирает
  `zengine-editor` целиком.
- `zengine-editor.exe --help` и `zengine-player.exe --help` не печатают справку, а запускают GUI; флаги смотреть в
  `args.rs` крейтов. У `zengine` справка есть: `zengine commands`.

## Стиль

- Код писать как окружающий: те же имена, идиомы и плотность комментариев. Комментарии и сообщения коммитов —
  по-английски, README и `docs/` — по-русски (кроме `docs/rust-port.md` и генерируемого `docs/CLI-REFERENCE.md`).
- Концы строк: репозиторий смешивает CRLF и LF (`.gitattributes`), не нормализовать. `sed -i` в Git Bash молча
  переводит CRLF в LF.
- Сообщение коммита: что и зачем, с цифрами замеров и результатом тестов, если они есть.
