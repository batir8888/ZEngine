# Командная строка `zengine`

`zengine` — единая утилита для разработчиков, CI и ИИ-агентов. Она работает с файлами проекта напрямую
(`project …`) или запускает `zengine-editor` / `zengine-player` дочерним процессом (`build`, `test run`,
`scripts exec`, `run`, `editor script`) и переводит их результат в общий формат.

Полный план развития (сцены, ассеты, сервер управления живым редактором, `[CliCommand]`) — в [CLI-PLAN.md](CLI-PLAN.md).
Сейчас реализован этап 1.

## Контракт вывода

* **stdout — только результат.** Лог дочернего процесса и прогресс идут в stderr (`-q` оставляет только ошибки).
* **Формат:** `--format human|json|ndjson`, `--json`, переменная `ZENGINE_FORMAT`. На терминале по умолчанию human,
  в пайпе и у агентов — json.
* **Конверт json** (в том числе при ошибке):

  ```json
  {"ok": false, "command": "test run", "data": {...},
   "errors": [{"code": "COMPILE_ERRORS", "message": "...", "file": "Assets/Scripts/A.cs", "line": 12, "col": 5, "id": "CS1002"}],
   "warnings": [], "durationMs": 5310}
  ```

* **ndjson:** строки `{"type":"log",...}` / `{"type":"progress",...}` по ходу работы и ровно одна последняя
  `{"type":"result", ...конверт}`. Если последней строки нет, вывод оборван.
* **Неизвестная команда или флаг** — ошибка `USAGE` (код 2), а не молчаливое игнорирование.
* `zengine commands --json` — машиночитаемый манифест: все команды, их аргументы, режим (`offline`/`batch`/`launch`),
  пишет ли команда в проект, возможные ошибки и таблица кодов выхода.

## Коды выхода

| Код | Токен (`errors[0].code`) | Значение | Повторять? |
|---|---|---|---|
| 0 | — | успех | — |
| 1 | `INTERNAL`, `ALREADY_EXISTS`, `TOOL_MISSING`, `RUN_FAILED`, `CHECKS_FAILED` | общая ошибка; уточняет токен | нет |
| 2 | `USAGE` | неверная командная строка | нет |
| 3 | `PROJECT_NOT_FOUND`, `PROJECT_INVALID` | нет проекта / проект повреждён или новее редактора | нет |
| 4 | `PROJECT_LOCKED` | проект открыт в редакторе | после закрытия |
| 5 | `COMPILE_ERRORS` | скрипты не компилируются; диагностика в `errors[]` и `data.diagnostics` | нет |
| 6 | `TESTS_FAILED` | тесты выполнены, есть упавшие | нет |
| 7 | `BUILD_FAILED` | сборка плеера не удалась | нет |
| 8 | `UNREACHABLE` | редактор/плеер не отвечает (зарезервировано для этапа 3) | да |
| 9 | `TIMEOUT` | истёк `--timeout`, процесс остановлен | да |
| 10 | `VALIDATION_FAILED` | проверка нашла ошибки | нет |
| 11 | `NOT_FOUND` | нет такой настройки, метода, файла | нет |

Агентам стоит ветвиться по токену, а не по тексту сообщения: токены не переименовываются.

## Общие флаги

| Флаг | Назначение |
|---|---|
| `-p, --project <DIR>` | проект; по умолчанию `ZENGINE_PROJECT`, затем текущая папка или ближайший родитель с проектом |
| `--format`, `--json`, `-q` | формат и подробность вывода |
| `--timeout <SECONDS>` | предельное время дочернего editor/player (код 9) |
| `--log-file <PATH>` | файл журнала дочернего процесса |
| `--editor <EXE>`, `--player <EXE>` | путь к `zengine-editor` / `zengine-player` (`ZENGINE_EDITOR`, `ZENGINE_PLAYER`); по умолчанию рядом с `zengine`, затем `PATH` |

## Команды

| Команда | Режим | Что делает |
|---|---|---|
| `version` | offline | версии CLI, редактора, формата проекта, interop скриптов |
| `commands` | offline | манифест команд и кодов выхода |
| `doctor` | offline | редактор, плеер, .NET, `ZEngine.dll`, DXC, версия и блокировка проекта |
| `completion <shell>` | offline | скрипт автодополнения (bash, zsh, fish, powershell, elvish) |
| `project new <DIR> [--name N] [--empty]` | offline | новый проект; `--empty` — без шаблонных скриптов и Physics.scene |
| `project info` | offline | имя, версии, сцены, build-сцены, пакеты, открыт ли в редакторе |
| `project settings get [KEY]` | offline | `ProjectSettings.json` целиком или по пути ключа (`gravity`, `buildScenes.0.path`, `layers.8`) |
| `project settings set KEY VALUE [--dry-run] [--force]` | offline | VALUE — JSON (строку можно без кавычек). Если движок прочитает значение иначе (тип, диапазон), команда ничего не пишет и завершается с `VALIDATION_FAILED`; `--force` записывает всё равно |
| `project validate` | offline | дубли и битые GUID в `.meta`, ссылки на отсутствующие ассеты и объекты (`{"$ref": id}`, `parent`), существование start/build-сцен |
| `project upgrade [--dry-run]` | offline | обновление формата проекта до версии редактора |
| `project clean --library\|--temp\|--logs\|--all [--dry-run]` | offline | удаление генерируемых папок |
| `project open [--scene S]` | launch | открыть проект в окне редактора и сразу вернуться |
| `build [--out DIR] [--development]` | batch | сборка плеера; `data` — `Library/LastBuildReport.json` |
| `build report` | offline | последний отчёт сборки |
| `build targets` | offline | доступные цели (только платформа этой машины) |
| `test run [--platform edit\|play\|all] [--filter TEXT] [--results FILE]` | batch | тесты проекта; `data.summary` и `data.failures` с сообщениями и стеком, NUnit XML на диске |
| `scripts exec <Namespace.Class.Method>` | batch | статический метод editor-кода (`--execute-method`) |
| `run [--headless --frames N] [--screenshot PNG] [--size WxH] [--scene S] [--server] [--env K=V]…` | batch | игра в плеере. Скрипты по умолчанию компилируются заново (`--no-compile` — взять собранные), headless-запуск идёт без звука (`--audio` включает). `data.logErrors` — ошибки из журнала игры |
| `editor script <FILE> [--window] [--scene S]` | batch | test-script редактора (`{"steps":[...]}`) в скрытом окне; `data.screenshots` — записанные снимки |

Команды, которые пишут в проект или запускают редактор, отказываются работать (`PROJECT_LOCKED`), пока проект
открыт в редакторе: иначе редактор и CLI перезапишут изменения друг друга. Править проект при открытом редакторе
будет можно через сервер управления (этап 3 плана).

## Примеры

```bat
zengine project new C:\Games\Demo --empty
zengine -p C:\Games\Demo project settings set buildScenes "[{\"path\":\"Assets/Scenes/Main.scene\",\"enabled\":true}]"
zengine -p C:\Games\Demo project validate
zengine -p C:\Games\Demo test run --platform all
zengine -p C:\Games\Demo run --headless --frames 300 --screenshot C:\Temp\shot.png
zengine -p C:\Games\Demo build --out C:\Games\Demo\Build\Win64 --json
```

Типичный цикл агента: правка файлов → `project validate` → `run --headless --frames N --screenshot …` (код 5
означает ошибки компиляции, их места — в `errors[]`) → `test run` → `build`.

## Изменения в editor/player

* `zengine-editor --log-file <path>`: журнал в указанный файл (раньше — только папка пользователя или `Logs/editor.log`).
* `zengine-editor --build <dir> --development-build`: development-сборка независимо от Build Settings.
* `zengine-player --log-file <path>` и `--no-audio` (без аудиоустройства — тихие автоматические прогоны).
