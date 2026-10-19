# План: CLI `zengine` для разработчиков и ИИ-агентов

## Контекст

Сейчас у ZEngine нет единого CLI. Есть разрозненные флаги `zengine-editor` (`--create-project`, `--build`, `--run-tests`, `--execute-method`, `--test-script`, `--headless`, `--frames`, `--screenshot`…) и `zengine-player` (`--headless`, `--server`, `--bench`…). Их разбирают вручную (`zengine-editor/src/app.rs:349`, `zengine-player/src/args.rs:74`):
- нет `--help`, `--version` и JSON-вывода;
- неизвестные флаги молча игнорируются;
- коды выхода конфликтуют: `2` у `--build` значит «плохой проект», а у `--run-tests` — «тесты упали».

Управлять запущенным редактором снаружи нельзя: в коде нет ни сокета, ни RPC.

В ТЗ (`docs/TZ.md:444-452`) пункты FR-CLI-01..03 закрыты частично, FR-CLI-04 (сервер управления для внешних агентов) не закрыт (`docs/COVERAGE.md:255`). Агент, делавший `samples/MessMonsters`, вручную правил scene JSON, `.meta` с GUID и ссылки `{"$ref":id}` и проверял результат через `zengine-player --headless --screenshot`. CLI должен сделать всё это командами с JSON-выводом.

**Решения пользователя:**
- отдельный бинарь `zengine` (крейт `zengine-cli`);
- управление живым редактором — JSON-RPC 2.0 по HTTP на loopback;
- входят атрибут `[CliCommand]` в C# и агентский skill/AGENTS.md;
- **не входят** MCP-сервер и менеджер версий/модулей/лицензий (FR-CLI-05 остаётся ✗).

## Что взято у других движков

| Идея | Откуда | Как применяем |
|---|---|---|
| Конверт `{ok, command, data, errors[], warnings[]}`, `--format human\|json\|ndjson`, последний кадр ndjson — `result` | Unity CLI (2026) | Единый формат вывода всех команд |
| Коды выхода с признаком «можно повторить» (7 — редактор недоступен, 8 — тесты упали) | Unity CLI | Таблица кодов ниже |
| `commands --format json` — манифест всего CLI | Unity CLI | `zengine commands --json` |
| `status --until-ready`, обнаружение редактора через lock-файл + токен | Unity CLI | `Temp/ZEngineRemote.json` + `zengine editor status --wait` |
| `[CliCommand]`/`[CliArg]` в C# → команды CLI | Unity `com.unity.pipeline` | `[CliCommand]` в `managed/ZEngine/EditorApi` |
| `eval "<C#>"`, `screenshot`, `get_scene_hierarchy` | Unity CLI | `zengine scripts eval`, `zengine editor screenshot`, `zengine scene tree --live` |
| JSON-RPC 2.0 поверх HTTP, `rpc.discover` (OpenRPC), `registry.schema` | Bevy Remote Protocol | Протокол сервера и `zengine schema …` |
| `--import`, `--check-only`, `--doctool`/`--dump-extension-api` | Godot | `zengine asset refresh`, `zengine scripts compile`, `zengine schema api` |
| `-dry` у команд записи, единые короткие алиасы (`-pp`) | O3DE | `--dry-run` у всех записывающих команд, `-p/--project` везде |
| Транзакция с undo для правок агента | Unreal Remote Control (`generateTransaction`) | Каждая живая правка — один шаг Undo |
| Сервер не должен умирать при ошибке компиляции скриптов | Анти-пример Unity Safe Mode | Сервер в Rust-ядре редактора, а не в C# |
| Неизвестный флаг — ошибка | Анти-пример Godot | clap: неизвестный аргумент → код 2 |

## Архитектура

### Крейты

- **`rust/crates/zengine-cli`** (новый): бинарь `zengine`, разбор аргументов на `clap` (derive), подкоманды `zengine <группа> <команда>`. Модули:
  - `output.rs` — конверт и форматы;
  - `exit.rs` — коды выхода и токены ошибок;
  - `registry.rs` — единый реестр команд; из него строятся `--help`, `zengine commands --json` и сверка с `rpc.discover`;
  - `project.rs` — поиск проекта;
  - `spawn.rs` — запуск editor/player;
  - `remote.rs` — RPC-клиент на `ureq`, он уже есть в `zengine-platform/src/http.rs`;
  - `cmd/*.rs` — по файлу на группу.
- **`rust/crates/zengine-remote`** (новый, lib): типы протокола (JSON-RPC request/response, коды ошибок), HTTP-сервер на `tiny_http` (синхронный, без tokio), discovery-файл и общая логика методов «сцена/ассеты» поверх `zengine-scene`/`zengine-assets`. Его используют и `zengine-editor`, и `zengine-player`.

### Три режима выполнения команд

Каждая команда в каталоге помечена режимом:

- **O — offline.** Прямые вызовы библиотек, без .NET и GPU:
  - `SceneSerializer` (`zengine-scene/src/serializer.rs:16`);
  - `AssetDatabase` (`zengine-assets/src/database.rs:58`);
  - `ProjectSettings` (`zengine-engine/src/settings.rs:26`);
  - `PackageManager` (`zengine-project/src/packages.rs:412`);
  - `create_project_on_disk` (`zengine-engine/src/scaffold.rs:205`);
  - `dxc::compile` (`zengine-render/src/dxc.rs:68`);
  - `upgrade_project` (`zengine-project/src/version.rs:130`).
- **B — batch.** CLI запускает `zengine-editor`/`zengine-player` дочерним процессом с существующими флагами и переводит их коды выхода в общую таблицу. Сборка, тесты и `--execute-method` живут внутри `impl EditorApp` (`app.rs:882-1004`, `build_pipeline.rs:263`), поэтому их не вызвать как библиотеку. Вынос этого кода в библиотеку — отдельная задача на будущее.
- **L — live.** JSON-RPC к запущенному редактору или плееру.

### Правило, когда редактор запущен

`Temp/EditorLock` с живым PID проверяется через `ProjectLock` (`zengine-project/src/lock.rs`).

- **Чтение** идёт из файлов. С `--live` оно идёт через RPC и видит несохранённое состояние редактора.
- **Запись** в проект с открытым редактором:
  - автоматически уходит через RPC, если сервер включён;
  - иначе падает с кодом 4 `PROJECT_LOCKED` и подсказкой (`--remote`/настройка).
  - Так CLI и редактор не перезаписывают файлы друг друга.

### Сервер управления (FR-CLI-04)

**Где живёт и когда включён:**
- Живёт в Rust-ядре редактора, поэтому работает и при ошибках компиляции C#.
- Включается явно, согласно NFR-SEC-04: флаг `--remote` у editor/player или настройка редактора «Разрешить локальных агентов» (по умолчанию выключена). `zengine editor start` передаёт `--remote` сам.
- Слушает только `127.0.0.1` на случайном порту.

**Discovery:**
- `Temp/ZEngineRemote.json` = `{pid, port, token, kind: "editor"|"player", version, project, startedAt}`.
- Запросы идут с заголовком `Authorization: Bearer <token>`.
- Файл удаляется при выходе. Если PID мёртв, CLI считает файл устаревшим.

**Потоки:**
- Движок однопоточный (`Engine` = `Rc`). HTTP-поток кладёт запрос в `mpsc`-очередь вместе с oneshot-каналом ответа.
- `EditorApp` разбирает очередь раз за кадр, рядом с обработкой автоматизации в главном цикле. Бюджет — N мс на кадр.
- Клиент ждёт ответ с таймаутом (код 9).
- В фоне (без фокуса) редактор не должен засыпать, пока очередь не пуста: idle-throttling будится запросом.

**Undo и `editor.command`:**
- Каждая мутирующая RPC-правка — одна запись Undo с именем `"Agent: <method>"`.
- `run_test_command` (`zengine-editor/src/automation.rs:103`) открывается как `editor.command` — escape hatch без структурированного результата. Новые структурированные методы на нём не строятся.

**`editor.status`** возвращает:
- `compileState`: ok | errors | compiling;
- `customCommandsLoaded`;
- `playMode`;
- `openScene`, `dirty`;
- `blockedByDialog`.

## Общий контракт CLI

**Глобальные флаги:**
- `-p/--project <dir>`. По умолчанию — поиск вверх от cwd до `ProjectSettings/ProjectSettings.json` + `Assets/`, а также `ZENGINE_PROJECT`.
- `--format human|json|ndjson`, `--json`. Без TTY по умолчанию json.
- `-q/--quiet`, `--non-interactive`/`--yes` (никаких промптов; в CI без `--yes` промпт → код 2).
- `--dry-run` у всех записывающих команд.
- `--timeout <s>`, `--log-file <path>`.
- `--editor <exe>`/`--player <exe>`. По умолчанию — рядом с `zengine.exe`, а также `ZENGINE_EDITOR`/`ZENGINE_PLAYER`.

**Вывод:**
- stdout содержит только результат (human-текст или конверт `{ok, command, data, errors:[{code, message, file?, line?, col?}], warnings[], durationMs}`).
- Логи и прогресс идут в stderr.
- Ошибка тоже выводится конвертом в stdout с `ok:false`.
- В ndjson прогресс идёт кадрами `{"type":"progress"|"log"}`, последний кадр всегда `{"type":"result",...}`.

**Коды выхода** (единые; старые коды editor/player CLI переводит):

| Код | Токен | Повторять? |
|---|---|---|
| 0 | — | — |
| 1 | `INTERNAL` | нет |
| 2 | `USAGE` (в т.ч. неизвестный флаг) | нет |
| 3 | `PROJECT_NOT_FOUND` / `PROJECT_INVALID` | нет |
| 4 | `PROJECT_LOCKED` (редактор открыт, сервер выключен) | после действия |
| 5 | `COMPILE_ERRORS` (C# или шейдеры) | нет |
| 6 | `TESTS_FAILED` | нет |
| 7 | `BUILD_FAILED` | нет |
| 8 | `UNREACHABLE` (редактор/плеер не отвечает, `REMOTE_DISABLED`) | да |
| 9 | `TIMEOUT` | да |
| 10 | `VALIDATION_FAILED` (`scene validate`, `project validate`) | нет |
| 11 | `NOT_FOUND` (объект/ассет/команда) | нет |
| 130 | прервано | — |

Флаги редактора сохраняют обратную совместимость. Строку «0/1/2» в `docs/COVERAGE.md:254` нужно исправить: сейчас там ещё есть 3 и 101.

**Адресация:**
- **Объекты сцены:** числовой `id` или путь по иерархии `Root/Child/Name` (с `#n` при дубликатах имён).
- **Ассеты:** путь `Assets/...`, GUID (32 hex) или `builtin:<Name>`, суб-ассеты через `<guid>#m0.0` / `#mat1` / `#anim0`.
- **Значения свойств:** JSON.
  - Строки `Assets/...` в полях-ссылках конвертируются в GUID, как в `component:` (`automation.rs`).
  - Ссылка на объект пишется как `{"$ref": id}` или `"@Root/Child"`.

## Каталог команд

Режим: O = offline, B = batch (дочерний процесс), L = live RPC, O/L = offline, а с `--live` или при открытом редакторе — RPC. В колонке RPC — метод сервера.

### Мета
| Команда | Режим | RPC | Что делает / `data` |
|---|---|---|---|
| `zengine version` | O | — | версии CLI, движка, `PROJECT_FORMAT`, `INTEROP_VERSION` |
| `zengine commands [--json]` | O | `rpc.discover` | манифест всех команд: аргументы, типы, режим, коды выхода |
| `zengine doctor` | O | — | наличие DXC (`dxc_path`), hostfxr/.NET (`find_hostfxr`), managed dir, GPU-адаптера, editor/player рядом, состояние lock и сервера; каждая проверка ok/warn/fail |
| `zengine completion <bash\|zsh\|pwsh\|fish>` | O | — | скрипт автодополнения (clap_complete) |

### Проект — `zengine project …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `new <dir> [--name N] [--empty]` | O | — | `create_project_on_disk`; `--empty` — без демо-скриптов и Physics.scene |
| `info` | O/L | `project.info` | имя, компания, версия, `startScene`, `buildScenes`, `buildTarget`, пакеты, editor открыт?, сервер? |
| `settings get [key]` / `settings set <key> <json>` | O/L | `project.settings.get/set` | чтение и правка `ProjectSettings.json` по пути ключа (`physics.gravity`, `buildScenes`) |
| `validate` | O | — | дубли и битые GUID в `.meta`, ссылки на несуществующие ассеты, `$ref` на несуществующие объекты, версия проекта; код 10 при ошибках |
| `upgrade [--dry-run]` | O | — | `check_project_version` + `upgrade_project` («обновление API» из FR-CLI-02) |
| `clean [--library] [--temp] [--logs] [--all]` | O | — | удаление генерируемых папок; запрещено при открытом редакторе |
| `open [--scene S]` | — | — | запуск GUI-редактора на проекте с `--remote` |

### Редактор (живой) — `zengine editor …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `start [--headless] [--scene S] [--wait]` | — | — | запускает резидентный редактор с `--remote`; с `--wait` ждёт готовности и печатает pid/port |
| `status [--wait] [--timeout s]` | L | `editor.status` | см. поля выше; без сервера `running:false` |
| `stop [--save] [--force]` | L | `editor.quit` | закрытие; при несохранённых изменениях без `--save`/`--force` — ошибка |
| `logs [--follow] [--level warn] [--since N] [--file]` | L/O | `editor.logs` | из кольцевого буфера `zengine_core::log::snapshot`; без редактора — хвост `Logs/editor.log`/`player.log` |
| `screenshot <out.png> [--view scene\|game] [--size WxH]` | L | `editor.screenshot` | снимок окна Scene/Game |
| `command "<cmd>"` | L | `editor.command` | escape hatch к `run_test_command` (`menu:…`, `nav-bake`, `window:Profiler`…) |
| `script <file.json>` | B/L | `editor.script` | прогон test-script (`automation.rs`); B = `--headless --test-script` |
| `undo` / `redo` / `save [--all]` | L | `editor.undo/redo/save` | |
| `select <obj…>` | L | `editor.select` | выделение в иерархии |

### Play mode — `zengine play …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `start` / `stop` / `pause` / `step [n]` | L | `play.start/stop/pause/step` | play mode редактора |
| `status` | L | `play.status` | playing, кадр, время |

### Сцены — `zengine scene …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `list` | O | `scene.list` | все `.scene` с GUID и признаком build-сцены |
| `new <path> [--template empty\|default]` | O/L | `scene.new` | |
| `open <path>` / `save [path]` | L | `scene.open/save` | |
| `tree [scene] [--depth n] [--components]` | O/L | `scene.tree` | иерархия: id, имя, active, tag, компоненты |
| `get <obj> [--component T]` | O/L | `object.get` | все компоненты и свойства объекта в JSON |
| `find [--name glob] [--tag t] [--component T]` | O/L | `object.find` | поиск объектов |
| `create <name> [--parent obj] [--pos x,y,z] [--component T…] [--primitive cube\|sphere…]` | O/L | `object.create` | возвращает id |
| `delete <obj>` / `rename <obj> <name>` / `reparent <obj> <parent> [--keep-world]` / `duplicate <obj>` | O/L | `object.delete/rename/reparent/duplicate` | |
| `set-active <obj> <bool>` / `set-tag <obj> <tag>` | O/L | `object.update` | |
| `component add <obj> <Type> [--props json]` | O/L | `component.add` | `Scene::add_component` (`zengine-scene/src/scene.rs:565`) |
| `component remove <obj> <Type>` | O/L | `component.remove` | |
| `component set <obj> <Type> <prop> <json>` (или `--props '{…}'`) | O/L | `component.set` | через `Archive`/`describe`; offline не валидирует поля C#-скриптов (их схема есть только в рантайме) — предупреждение в `warnings` |
| `validate [scene]` | O | — | ссылки, дубли id, неизвестные типы компонентов; код 10 |

Все команды `scene` принимают `--scene <path>`. По умолчанию это `startScene`, а в live — открытая сцена. Offline-запись делается так: загрузить через `SceneSerializer::load` → правка → `save` в детерминированный JSON.

### Префабы — `zengine prefab …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `create <obj> <out.prefab>` | O/L | `prefab.create` | `prefab::create_asset` |
| `variant <base.prefab> <out.prefab>` | O/L | `prefab.variant` | `create_variant` |
| `instantiate <prefab> [--parent obj] [--pos]` | O/L | `prefab.instantiate` | `prefab::instantiate` |
| `apply <obj>` / `revert <obj>` / `unpack <obj>` | O/L | `prefab.apply/revert/unpack` | |

### Ассеты — `zengine asset …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `list [--type T] [--path glob]` | O | `asset.list` | путь, GUID, тип (`AssetType::from_extension`) |
| `info <path\|guid>` | O | `asset.info` | meta, настройки импортёра, суб-ассеты (меши, материалы, клипы модели) |
| `refresh` | O/L | `asset.refresh` | `AssetDatabase::refresh` — создаёт недостающие `.meta` (аналог Godot `--import`) |
| `create <type> <path> [--props json]` | O/L | `asset.create` | material, folder, scene, script, shader, controller…; пишет файл + `.meta` с GUID |
| `move <src> <dst>` / `rename` / `duplicate` / `delete` | O/L | `asset.move/…` | вместе с `.meta`, GUID сохраняется; `delete` — с проверкой ссылок (`--force`) |
| `refs <asset>` / `deps <asset>` | O | `asset.refs/deps` | `find_references` / `dependencies` |
| `import-settings get <asset>` / `set <asset> <json>` | O/L | `asset.importSettings.*` | `importer_settings` / `set_importer_settings` |
| `reimport <asset…>` | L | `asset.reimport` | `invalidate_asset` (+ `reimport_custom`) |
| `material set <mat> <prop> <json>` / `material shader <mat> <shader>` | O/L | `material.set` | |
| `export-package <out> <paths…> [--deps]` / `import-package <file>` | O/L | `asset.exportPackage/importPackage` | FR-CLI-02 «экспорт пакета» |

### Схемы и интроспекция — `zengine schema …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `components` | O | `schema.components` | список регистрируемых типов (`ComponentRegistry::addable_names`) |
| `component <Type>` | O | `schema.component` | JSON Schema свойств из `describe`/`PropInfo` (тип, диапазон, asset-ref) — аналог BRP `registry.schema` |
| `scene` | O | — | JSON Schema файла `.scene`/`.prefab` |
| `script <ClassName>` | L/B | `schema.script` | сериализуемые поля C#-скрипта (из ScriptHost) |
| `api [--out api.json]` | B | — | дамп C# API (`tools/apidocs/apidump`) — аналог Godot `--doctool` |

### Скрипты C# — `zengine scripts …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `new <Name> [--template monobehaviour\|editor\|test…] [--dir]` | O | `scripts.new` | `create_script_asset` (`zengine-script/src/templates.rs:156`) |
| `compile [--platform editor\|player] [--strict]` | B/L | `scripts.compile` | диагностика в JSON `{file, line, col, severity, id, message}`; код 5 при ошибках; `--strict` — warnings тоже ошибки |
| `solution` | O | — | `write_script_solution` (csproj/sln для IDE) |
| `exec <NS.Class.Method>` | B/L | `scripts.execute` | B = `--execute-method` |
| `eval "<C#>"` / `eval --file f.cs` | L | `scripts.eval` | выполнение C# в живом редакторе (Roslyn scripting) с возвратом результата в JSON |

### Пользовательские команды — `zengine cmd …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `list` | L/B | `cmd.list` | все `[CliCommand]` проекта: имя, описание, аргументы со схемой |
| `run <name> [--arg value…] [--args json]` | L/B | `cmd.run` | вызов; результат — JSON-сериализованное возвращаемое значение |

### Тесты — `zengine test …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `run [--platform edit\|play\|all] [--filter text] [--results file.xml]` | B/L | `test.run` | B = `--run-tests`; `data` = сводка passed/failed/skipped + упавшие тесты с сообщением; код 6 |
| `list [--platform]` | B/L | `test.list` | `TestSession::list` |

### Сборка и запуск — `zengine build …`, `zengine run`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `build [--target windows\|linux] [--out dir] [--development] [--server] [--scenes a,b]` | B/L | `build.run` | B = `--project --build`; `data` = `LastBuildReport.json`; код 7 |
| `build report` | O | — | последний `Library/LastBuildReport.json` |
| `build targets` | O | — | доступные цели (только хостовая ОС) |
| `run [--scene S] [--headless --frames N] [--screenshot out.png] [--size WxH] [--server --tickrate N] [--compile] [--env K=V]` | B | — | `zengine-player`; `data` = код выхода игры, путь скриншота, хвост `player.log` с ошибками; аудио глушится (`AudioListener.volume=0` / env) по умолчанию при `--headless` |
| `run --remote` | B+L | `player.*` | плеер с сервером: те же `scene.tree/object.get/component.set/screenshot` для инспекции живой игры |

### Шейдеры — `zengine shader …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `compile <file> [--entry main] [--stage vs\|ps\|cs] [--define K=V]` | O | — | `dxc::compile`; ошибки DXC в JSON; код 5 |
| `check` | O | — | компилирует все `.hlsl/.shader/.shadergraph` проекта |
| `cache clear` | O | — | очистка `%LOCALAPPDATA%\ZEngine\ShaderCache` |

### Пакеты — `zengine package …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `list` | O | `package.list` | manifest + lock |
| `add <name>[@ver] [--registry url]` / `remove <name>` | O/L | `package.add/remove` | `PackageManager::add_dependency`; «указание реестра» из FR-CLI-02 |
| `resolve` | O | — | `PackageManager::resolve` |

### Производительность — `zengine profile …`, `zengine bench …`
| Команда | Режим | RPC | Что делает |
|---|---|---|---|
| `profile capture [--frames N] [--out f.csv]` | L | `profile.capture` | `Profiler::to_csv` + `RendererStats` |
| `bench run [--scene] [--frames]` | B | — | `zengine-player --headless --bench` → JSON |
| `bench compare <base> <new>` | O | — | порт `tools/bench/compare.py` (порог шума 5%) |

### Агенты — `zengine skill …`
| Команда | Режим | Что делает |
|---|---|---|
| `skill show` | O | печатает встроенную инструкцию для агентов (как пользоваться CLI, адресация, коды выхода, типичные циклы «правка → compile → run --headless --screenshot») |
| `skill install [--target claude\|agents-md] [--dir]` | O | пишет `.claude/skills/zengine/SKILL.md` или `AGENTS.md` в корень проекта |

**Покрытие FR-CLI-02:** путь проекта, создание проекта, платформа, метод-точка входа, путь журнала, тесты, экспорт пакета, обновление API и реестр закрываются командами выше. Учётные данные лицензии и отключение телеметрии к движку не применимы: лицензирования и телеметрии нет. Это записывается в `COVERAGE.md`.

## `[CliCommand]` в C#

- В `managed/ZEngine/EditorApi` добавляются:
  - `[CliCommand(string name, string description, MainThread = true)]` на static-метод;
  - `[CliArg(string name, string description)]` на параметры.
- Поддерживаемые типы: string, числа, bool, enum, `Vector3`, массивы и JSON-объекты.
- Возвращаемое значение сериализуется в JSON.
- ScriptHost после компиляции собирает реестр. Новые команды `call_managed`: `{"cmd":"cliList"}` и `{"cmd":"cliRun","name":…,"args":{…}}`; они вызываются через `ScriptSystem::call` (`zengine-script/src/system.rs:462`).
- **Live:** RPC `cmd.list/cmd.run`.
- **Batch:** новый флаг редактора `--cli-command <name> --cli-args <json>`, результат пишется в файл, путь к которому передаёт CLI.
- **Скрипты не компилируются:** `cmd.list` возвращает `customCommandsLoaded:false` и код 5 с диагностикой.

## Доработки существующих бинарей

- **`zengine-editor`:**
  - флаг `--remote [--remote-port N]` и настройка «Разрешить локальных агентов»;
  - `--log-file <path>`;
  - `--compile-scripts [--diagnostics-out f.json]`;
  - `--cli-command`;
  - разбор RPC-очереди в главном цикле.
- **`zengine-player`:** `--remote` (подмножество методов: scene/object/component/screenshot/logs) и `--log-file`.
- **Диагностика компиляции:**
  - поднять лимит 100 диагностик (`managed/ZEngine/Scripting/ScriptCompiler.cs:128`);
  - убрать фиксированный буфер 64 KB (`zengine-script/src/system.rs:333`) — передавать длину или выделять буфер по запросу;
  - иначе агенты получают обрезанные ошибки.
- **`scripts/dist.ps1`:** собирать и класть в `dist/` `zengine.exe` (`cargo build -p zengine-cli`).

## Этапы

1. **Каркас:**
   - крейт `zengine-cli`, clap, конверт, коды выхода, поиск проекта, реестр команд;
   - `version`, `commands`, `doctor`, `completion`;
   - `project new/info/settings/validate/upgrade/clean`;
   - batch-обёртки `build`, `test run`, `scripts exec`, `run`, `editor script`;
   - `--log-file` у editor/player;
   - `dist.ps1`.
2. **Offline-данные:** `scene`, `prefab`, `asset`, `schema components/component/scene`, `package`, `shader`, правило lock/`PROJECT_LOCKED`.
3. **Сервер** (сделано; `run --remote` — на этапе 5):
   - крейт `zengine-remote`, discovery, очередь главного потока, undo-транзакции;
   - `editor start/status/stop/logs/screenshot/command/undo/save/select`, `play`;
   - live-ветки `scene/prefab/asset/project` (O/L);
   - `profile capture`;
   - `run --remote`.
4. **Скрипты** (сделано, с отличиями от плана ниже):
   - `scripts compile` с JSON-диагностикой и снятием лимитов;
   - `scripts eval`, `scripts new/solution`, `schema script`;
   - `[CliCommand]` + `cmd list/run`;
   - `schema api`.

   Как сделано:
   - полный список диагностик идёт через манифест `Assemblies.json` (у каждой сборки — свои ошибки и предупреждения,
     их сохраняют и неизменённые сборки), а не через буфер `CompileProject`: буфер 64 KB и текст журнала (до 100
     строк, теперь ошибки первыми) остались, но агенты их больше не читают;
   - вместо флагов `--cli-command`/`--compile-scripts` у редактора один общий `--rpc <метод> --rpc-params --rpc-result`:
     скрытый редактор выполняет метод сервера тем же кодом, что и живой;
   - у `[CliCommand]` нет параметра `MainThread`: команды всегда выполняются на главном потоке;
   - `scripts eval` компилирует фрагмент тем же Roslyn (`Microsoft.CodeAnalysis.CSharp`), без пакета Scripting.
5. **Агенты и документация** (сделано):
   - `skill show/install`, `AGENTS.md`;
   - `docs/CLI.md` (генерируется из `zengine commands --json`);
   - раздел в README;
   - обновить FR-CLI в `docs/COVERAGE.md`;
   - `bench run/compare`.

   Как сделано, вместе с остатком прошлых этапов:
   - инструкция для агентов зашита в `zengine` (`skill show`); `skill install` пишет skill Claude Code или раздел
     `AGENTS.md` проекта (между метками, остальное не трогается);
   - `docs/CLI.md` остался написанным вручную (контракт, режимы, примеры), а генерируется справочник
     `docs/CLI-REFERENCE.md` (`zengine commands --markdown`); тест падает, если он устарел;
   - `bench compare` — порт `tools/bench/compare.py` (те же метрики и порог 5 %), `--fail-on-worse` для CI;
   - `test list`; `build --target windows|linux` и `--server` (собрать можно только под ОС этой машины);
   - `run --remote`: сервер управления в плеере со своим discovery-файлом, команды `player …` и флаг `--game` для
     команд сцены (вместо методов `player.*` для сцены — те же `scene.*`/`object.*`/`component.*`).
   - Не сделано: `build --scenes` (плеер берёт список сцен из `ProjectSettings.json` сборки, его пришлось бы
     переписывать при копировании).

## Ключевые файлы

- **Новые:**
  - `rust/crates/zengine-cli/{Cargo.toml, src/main.rs, src/output.rs, src/exit.rs, src/registry.rs, src/project.rs, src/spawn.rs, src/remote.rs, src/cmd/*.rs}`;
  - `rust/crates/zengine-remote/src/{lib.rs, server.rs, protocol.rs, discovery.rs, methods/*.rs}`;
  - `managed/ZEngine/EditorApi/CliCommand.cs`;
  - `docs/CLI.md`.
- **Изменяемые:**
  - `rust/crates/zengine-editor/src/app.rs` (флаги, очередь RPC в главном цикле);
  - `zengine-editor/src/automation.rs` (`editor.command`);
  - `zengine-player/src/args.rs`, `zengine-player/src/lib.rs`;
  - `zengine-script/src/system.rs`;
  - `managed/ZEngine/Scripting/ScriptCompiler.cs`, ScriptHost;
  - `scripts/dist.ps1`, `README.md`, `docs/COVERAGE.md`.

## Проверка

- **Юнит-тесты `zengine-cli`:** формат конверта, коды выхода, поиск проекта, разбор адресов `Root/Child`, ошибка на неизвестный флаг (код 2).
- **Интеграционные тесты** (`zengine-cli/tests/`, `assert_cmd`): на временном проекте, созданном `zengine project new` в temp-папке, — никогда на `samples/MessMonsters`.
  - Цикл `scene create → component add → component set → scene tree --json`, затем повторная загрузка сцены через `SceneSerializer` совпадает.
  - `asset create material` → `.meta` с валидным GUID; `asset move` сохраняет GUID; `project validate` ловит битую ссылку (код 10).
  - `scripts compile` на скрипте с ошибкой → код 5 и JSON с file/line.
  - `test run` → код 6 на падающем тесте.
  - `build` → `LastBuildReport.json`.
- **Live-тесты:** запустить `zengine-editor --headless --remote` на временном проекте, затем:
  - `editor status --wait`, `scene tree --live`, `component set`, `editor undo`;
  - `scripts eval "1+2"`, `cmd run` для тестовой `[CliCommand]`;
  - сломать скрипт → сервер отвечает, `compileState: errors`;
  - `editor stop`, discovery-файл удалён.
- **Ручной прогон** на копии MessMonsters из scratchpad: `zengine run --headless --frames 300 --screenshot shot.png`. Тестовые прогоны без звука.
- `cargo test -p zengine-cli -p zengine-remote` (при нехватке файла подкачки — `-j 2`), `cargo clippy --all-targets -- -D warnings`.
