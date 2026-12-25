---
name: zengine-cli
description: "Управляй проектом ZEngine через CLI zengine. Применяй для правки сцен, объектов, префабов и ассетов, подключения к открытому редактору и координации правок нескольких агентов."
---

# Сцены и ассеты через zengine

**Взаимодействуй с ZEngine только через CLI `zengine` и публичный C# API движка.** Не управляй GUI, не вызывай RPC и внутренние функции напрямую, не читай и не изменяй файлы сцен, префабов, моделей `.zmodel`, метаданных и настроек в обход этих интерфейсов. Если оба интерфейса не поддерживают нужную операцию, сообщи об ограничении.

В PowerShell `$z` — путь к `zengine.exe` из поставки проекта, `PATH` или `dist/` движка. `$project` — корень игры с `ProjectSettings/ProjectSettings.json`. Для живых команд бери CLI той же поставки, что редактор. Справку дают `& $z commands --json` и `& $z scene create --help`. Флаг `--help` у редактора и плеера открывает GUI.

## Определи, где находится актуальная сцена

```powershell
& $z -p $project project info --json
& $z -p $project scene list --json
```

| Цель | Как читать и записывать |
|---|---|
| Файл на диске | Передавай `--scene Assets/Scenes/Main.scene` с фактическим путём. Без него большинство операций со сценой выбирает `startScene`. |
| Открытый редактор | Проверь `openInEditor`, `controlServer` и `editor status`. `scene tree --live` показывает несохранённые правки. Запись при открытом проекте идёт через редактор. Проверь предупреждения о сохранении. |
| Запущенная игра | `--session <имя> scene tree --game` читает плеер, запущенный через `run --remote`. Правки в нём временные. |

В ответе `--json` проверь код выхода, `ok`, `errors[].code` и `warnings`, данные бери из `data`. При `PROJECT_LOCKED` выясни, есть ли доступ к серверу редактора. Не обходи блокировку записью файла. При `TIMEOUT` или `UNREACHABLE` проверь статус и перечитай объект до повтора записи. Сохранение и закрытие чужого редактора затронет и его несвязанные изменения.

## Проверь начальное состояние курсора

У новой игры указатель заблокирован и скрыт. Оба ключа могут отсутствовать в `ProjectSettings.json`. CLI возвращает действующие настройки проекта в `data.value`. Передавай ключ без префикса `app.`.

```powershell
& $z -p $project project settings get defaultCursorLocked --json
& $z -p $project project settings get defaultCursorVisible --json
```

Если игре постоянно нужен свободный указатель, выполни обе команды и перечитай значения.

```powershell
& $z -p $project project settings set defaultCursorLocked false --json
& $z -p $project project settings set defaultCursorVisible true --json
```

Настройки применяются до `Awake` при входе в Play. Для временного меню меняй `Cursor.lockState` и `Cursor.visible` в игровом коде. `project settings get` не показывает их текущие значения в плеере. Проверь также скрипты, которые могут переопределять оба свойства.

## Измени объект и проверь ссылки

Пример для закрытого проекта в PowerShell 7.3+ с обычной передачей аргументов. Подставь нужную сцену. Если объект уже существует, начни с `scene get` и меняй только нужные свойства.

```powershell
$scene = 'Assets/Scenes/Main.scene'
& $z -p $project scene tree --scene $scene --depth 2 --json
& $z -p $project schema component MeshRenderer --json
& $z -p $project scene create Orb --primitive sphere --pos '0,1,0' --scene $scene --json
& $z -p $project scene component set Orb MeshRenderer tint '[1,0.6,0.05,1]' --scene $scene --json
& $z -p $project scene get Orb --scene $scene --json
& $z -p $project scene validate --scene $scene --json
& $z -p $project project validate --json
```

- Различай одноимённые объекты по `id` или пути `Root/Child#2`, компоненты по типу и номеру `Light#2`. Для скрипта узнай имена полей через `schema script EnemyAI`. Офлайн-запись пропускает даже опечатки в полях C#.
- Для ссылок на объект используй `"@Root/Child"`, на ассет — путь `Assets/...` или GUID. Вектор поворота `--rot` при создании задаётся в градусах, `Transform.rotation` в данных объекта имеет четыре компонента.
- Команда `asset refresh` создаёт отсутствующие `.meta` во всём проекте. Оцени объём через `--dry-run`. Переноси существующие ассеты через `asset move` вместе с GUID. Для префаба используй `prefab create Orb Assets/Orb.prefab`, для копии — `prefab instantiate Assets/Orb.prefab --name Orb2`. Перед `prefab apply` выясни, должны ли изменения распространиться на остальные экземпляры.
- Для общей сцены используй `--agent <id>`, `agent register` и `lease acquire` на изменяемое поддерево. Защити запись актуальной `--if-match-rev`, освободи свою аренду по завершении. Живой `scene batch "@ops.json" --dry-run` проверяет массив операций `{method, params}` до атомарного применения (до 256 операций). При конфликте перечитай сцену и пересчитай изменения.
