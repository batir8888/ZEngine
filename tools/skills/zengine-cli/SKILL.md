---
name: zengine-cli
description: Работа с проектами ZEngine через CLI zengine: сцены, префабы, ассеты, компиляция C#, eval, свои [CliCommand], живой редактор, запущенная игра (--game), мультиагентная координация (agent, lease, scene batch/shard), тесты, сборка и профайлинг. Применяй для любых операций с файлами проекта, запуска проверок и автоматизации редактора/плеера вместо ручной правки JSON.
---

# Командная строка `zengine`

Всегда управляй проектом (`ProjectSettings/ProjectSettings.json`, `Assets/`) через `zengine`, а не ручной правкой `.scene`, `.prefab`, `.meta` или `ProjectSettings.json`: CLI сохраняет GUID, ID объектов, ссылки и проверяет типы полей.

## Подготовка и контракт вывода

- Найди `zengine` (`dist/zengine.exe`, `rust/target/release/zengine.exe` или `PATH`). Для живых команд версии CLI и редактора/плеера должны совпадать. `zengine-editor.exe --help` запускает GUI.
- Передавай `--json` (без терминала JSON включён по умолчанию). В `stdout` всегда один конверт `{ok, command, data, errors: [{code, message, file?, line?, col?, id?}], warnings, durationMs}`; логи идут в `stderr`.
- Ветвись по `errors[0].code` и коду выхода, а не по тексту:
  `0` ok · `1` INTERNAL / ALREADY_EXISTS / TOOL_MISSING / RUN_FAILED / CHECKS_FAILED / RESOLVE_FAILED / UNSAVED_CHANGES · `2` USAGE · `3` PROJECT_NOT_FOUND / PROJECT_INVALID · `4` PROJECT_LOCKED · `5` COMPILE_ERRORS · `6` TESTS_FAILED · `7` BUILD_FAILED · `8` UNREACHABLE / REMOTE_DISABLED (повторить) · `9` TIMEOUT (повторить) · `10` VALIDATION_FAILED · `11` NOT_FOUND.
- Полный машиночитаемый манифест: `zengine commands --json`; справочник — `docs/CLI-REFERENCE.md`.

## Основные циклы

### Осмотр и правка проекта (offline / live)

```powershell
zengine -p $project project info --json
zengine -p $project scene list --json
zengine -p $project scene tree --depth 2 --json
zengine -p $project scene get "Player" --json
zengine -p $project schema components --json
zengine -p $project schema script EnemyAI --json
zengine -p $project schema api --filter Rigidbody --json

zengine -p $project scene create Enemy --primitive capsule --pos 3,1,0 --component Rigidbody --json
zengine -p $project scene component set Enemy Rigidbody mass 2 --json
zengine -p $project scene component add Enemy EnemyAI --props '{"speed":4,"target":"@Player"}' --json
zengine -p $project asset create material Assets/Materials/Enemy --props '{"color":[1,0.2,0.2]}' --json
zengine -p $project scene component set Enemy MeshRenderer material Assets/Materials/Enemy.mat --json
zengine -p $project prefab create Enemy Assets/Prefabs/Enemy.prefab --json
zengine -p $project scene validate --json
zengine -p $project project validate --json
```

Адресация: объекты по числовому `id` или пути (`Root/Child`, `Name#2`), ассеты по `Assets/...` или 32-hex GUID, компоненты по типу (`Light`, `Light#2`) или классу C#. В ссылочных полях `Assets/...` превращается в GUID, `"@Root/Child"` — в `{"$ref": id}`. Записывающие команды поддерживают `--dry-run`.

### Код, тесты, запуск и сборка

```powershell
zengine -p $project scripts new EnemyAI --json
zengine -p $project scripts compile --strict --json
zengine -p $project scripts eval "Object.FindObjectsByType<Light>(FindObjectsSortMode.None).Length" --json
zengine -p $project cmd list --json
zengine -p $project cmd run level.spawn --arg count=3 --json
zengine -p $project test run --platform all --json
zengine -p $project run --headless --frames 300 --screenshot "$project/Temp/shot.png" --json
zengine -p $project build --profile Release --json
```

### Живой редактор и запущенная игра

```powershell
zengine -p $project editor start --headless --wait --json
zengine -p $project scene tree --live --json
zengine -p $project editor screenshot "$project/Temp/game.png" --view game --json
zengine -p $project editor save --json
zengine -p $project editor stop --save --json

zengine -p $project --session s1 run --remote --headless --json
zengine -p $project --session s1 player status --json
zengine -p $project --session s1 scene tree --game --json
zengine -p $project --session s1 player input --key W --down true --json
zengine -p $project --session s1 player step 15 --json
zengine -p $project --session s1 player input --reset --json
zengine -p $project --session s1 player screenshot "$project/Temp/frame.png" --json
zengine -p $project --session s1 player stop --json
```

### Профайлинг

```powershell
zengine -p $project profile capture --frames 10 --out "$project/Temp/prof.csv" --json
zengine -p $project profile trace --out "$project/Temp/trace.json" --json
zengine -p $project profile recording --out "$project/Temp/run.zprof.json" --json
zengine -p $project profile compare "$project/Temp/base.zprof.json" "$project/Temp/run.zprof.json" --json
zengine -p $project profile memory --json
zengine -p $project profile rdoc-capture --json
```

Для замеров в запущенном плеере добавляй `--game` (в плеере `profile capture` возвращает текущие выборки без ожидания `--frames`).

## Мультиагентная работа

При работе нескольких агентов с одним редактором передавай `--agent <id>` (`ZENGINE_AGENT`) и при необходимости `--if-match-rev <rev>` (`ZENGINE_IF_MATCH_REV`), а для параллельных плееров — `--session <name>` (`ZENGINE_SESSION`):

```powershell
zengine -p $project --agent a1 agent register --role level --note "building props" --scope scene:Assets/Scenes/Main.scene --json
zengine -p $project --agent a1 lease acquire scene:Assets/Scenes/Main.scene#Props --ttl 120 --json
zengine -p $project --agent a1 scene batch "@ops.json" --label "Spawn Props" --json
zengine -p $project --agent a1 scripts compile --check-only --json
zengine -p $project --agent a1 agent events --since 0 --exclude-self --json
zengine -p $project --agent a1 editor undo --scene Assets/Scenes/Main.scene --json
zengine -p $project --agent a1 lease release --all --json
zengine -p $project --agent a1 agent unregister --json
```

Для бесконфликтного слияния больших сцен используй `scene shard` и `scene merge-shards`.

## Частые ловушки

- `PROJECT_LOCKED` (код 4): проект открыт в редакторе без сервера управления (`--remote` / Preferences → Allow local agents).
- `UNREACHABLE` / `REMOTE_DISABLED` (код 8): проверь `zengine editor status` или `zengine player status`.
- В headless-режиме `zengine run` требует `--frames` (или `--remote`); звук выключен без `--audio`.
- `lighting bake` требует закрытого редактора (`PROJECT_LOCKED`).
- Для подробного описания команд и протокола JSON-RPC смотри `docs/CLI.md` и `docs/CLI-REFERENCE.md`.
