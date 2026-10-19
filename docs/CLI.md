# Командная строка `zengine`

`zengine` — единая утилита для разработчиков, CI и ИИ-агентов. Она работает с файлами проекта напрямую
(`project …`, `scene …`, `prefab …`, `asset …`, `schema …`, `package …`, `shader …`) или запускает
`zengine-editor` / `zengine-player` дочерним процессом (`build`, `test run`, `scripts exec`, `run`,
`editor script`) и переводит их результат в общий формат.

Полный план развития (сцены, ассеты, сервер управления живым редактором, `[CliCommand]`) — в [CLI-PLAN.md](CLI-PLAN.md).
Сейчас реализованы этапы 1 и 2 (offline-данные).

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
| 1 | `INTERNAL`, `ALREADY_EXISTS`, `TOOL_MISSING`, `RUN_FAILED`, `CHECKS_FAILED`, `RESOLVE_FAILED` | общая ошибка; уточняет токен | нет |
| 2 | `USAGE` | неверная командная строка | нет |
| 3 | `PROJECT_NOT_FOUND`, `PROJECT_INVALID` | нет проекта / проект повреждён или новее редактора | нет |
| 4 | `PROJECT_LOCKED` | проект открыт в редакторе | после закрытия |
| 5 | `COMPILE_ERRORS` | скрипты или шейдеры не компилируются; диагностика в `errors[]` и `data.diagnostics` | нет |
| 6 | `TESTS_FAILED` | тесты выполнены, есть упавшие | нет |
| 7 | `BUILD_FAILED` | сборка плеера не удалась | нет |
| 8 | `UNREACHABLE` | редактор/плеер не отвечает (зарезервировано для этапа 3) | да |
| 9 | `TIMEOUT` | истёк `--timeout`, процесс остановлен | да |
| 10 | `VALIDATION_FAILED` | проверка нашла ошибки; движок прочитал бы значение свойства иначе; на удаляемый ассет есть ссылки | нет |
| 11 | `NOT_FOUND` | нет такой настройки, метода, файла, объекта, компонента, свойства, ассета | нет |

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

### Сцены, префабы, ассеты (offline)

Команды `scene …` и `prefab …` работают со сценой `--scene <Assets/….scene или GUID>`, по умолчанию — со
`startScene` проекта. Сцена загружается через систему префабов (экземпляры подтягивают свои ассеты, как в
редакторе), правится и сохраняется детерминированным JSON: повторное сохранение без правок даёт тот же файл.
Каждая записывающая команда принимает `--dry-run`.

| Команда | Что делает |
|---|---|
| `scene list` | все `.scene` с GUID, признаками start- и build-сцены |
| `scene new <PATH> [--template default\|empty]` | новая сцена (`default` — камера и направленный свет, как File > New Scene) |
| `scene tree [SCENE] [--depth N] [--components]` | иерархия: `id`, `name`, `path`, `active`, `tag`, `layer`, ссылка на префаб, типы компонентов; `--components` — все свойства |
| `scene get <OBJ> [--component T]` | объект со всеми компонентами и свойствами (или один компонент) |
| `scene find [--name GLOB] [--tag T] [--component T]` | поиск объектов (`*` и `?` в имени) |
| `scene create <NAME> [--parent OBJ] [--pos X,Y,Z] [--rot X,Y,Z] [--scale X,Y,Z] [--primitive cube\|sphere\|…] [--component T]… [--tag T]` | новый объект; `data.id` и `data.path`; `--primitive` — встроенный меш с коллайдером, как GameObject > 3D Object |
| `scene delete <OBJ>` / `rename <OBJ> <NAME>` / `reparent <OBJ> <PARENT\|/> [--keep-world] [--index N]` / `duplicate <OBJ>` | правка иерархии (`/` — корень сцены) |
| `scene set-active <OBJ> <true\|false>` / `set-tag <OBJ> <TAG>` | активность и тег (незнакомый проекту тег — предупреждение) |
| `scene component add <OBJ> <TYPE> [--props JSON]` | тип из `schema components` или имя C#-класса проекта (компонент Script) |
| `scene component remove <OBJ> <TYPE>` | `Type#2` — второй компонент этого типа; Transform удалить нельзя |
| `scene component set <OBJ> <TYPE> <PROP> <JSON>` или `--props '{…}'` `[--force]` | свойства по описанию движка (`describe`); правила — ниже |
| `scene validate [SCENE]` | без аргумента — все сцены: дубли `id`, битые `parent` и `{"$ref"}`, неизвестные типы компонентов, ссылки на отсутствующие ассеты, отсутствующие C#-классы (предупреждение); код 10 |
| `prefab create <OBJ> <OUT.prefab>` | объект с детьми становится ассетом и его экземпляром |
| `prefab variant <BASE.prefab> <OUT.prefab>` | вариант префаба |
| `prefab instantiate <PREFAB\|MODEL> [--parent OBJ] [--pos X,Y,Z] [--name N]` | экземпляр префаба или модели; `data.id` |
| `prefab apply <OBJ>` / `revert <OBJ>` / `unpack <OBJ>` | для экземпляра, которому принадлежит объект; `data.overrides` — что отличалось от ассета |
| `asset list [--type T] [--path GLOB]` | путь, GUID, тип (`material`, `scene`, `prefab`, `texture`, `model`, `controller`…); `**` в шаблоне проходит через папки |
| `asset info <ASSET>` | `.meta`, настройки импорта и значения по умолчанию, суб-ассеты модели (`<guid>#m0.0`, `#mat0`, `#tex0`, `#anim0`), база варианта, вложенные префабы |
| `asset refresh` | создаёт недостающие `.meta` (новые GUID), как редактор при открытии проекта |
| `asset create <folder\|material\|scene\|prefab\|script\|shader\|shadergraph\|compute\|controller\|animation\|text\|scriptable-object> <PATH> [--props JSON] [--class C]` | файл и `.meta`; расширение добавляется само; `--props` — свойства материала или значения полей ассета `ScriptableObject` (`.asset`, класс в `--class`, синоним вида — `config`; класс и поля offline не проверяются, отсутствующие поля берут значения по умолчанию класса) |
| `asset move <SRC> <DST>` / `rename <ASSET> <NAME>` | вместе с `.meta`, GUID сохраняется; сцены в `startScene`/`buildScenes` переписываются на новый путь |
| `asset duplicate <ASSET> [DST]` | копия с новым GUID |
| `asset delete <ASSET> [--force]` | при ссылках из других ассетов — `VALIDATION_FAILED` и список в `data.references`; `--force` удаляет всё равно |
| `asset refs <ASSET>` / `deps <ASSET> [--recursive]` | кто ссылается на ассет / на что ссылается он |
| `asset import-settings get <ASSET>` / `set <ASSET> <JSON> [--replace]` | объект `importer` в `.meta`; `set` дописывает ключи (`--replace` заменяет объект), незнакомый импортёру ключ — предупреждение |
| `asset material set <MAT> <PROP> <JSON> [--force]` / `material shader <MAT> <SHADER>` | свойства материала (`color`, `metallic`, `albedoMap`…; у материала со своим шейдером — его свойства по имени); шейдер — `Standard`, `Unlit` или ассет `.shader`/`.shadergraph` |
| `asset export-package <OUT> <PATH>… [--deps]` / `import-package <FILE>` | пакет `.zenginepackage` с файлами и `.meta` (GUID сохраняются); при импорте ассет с тем же GUID заменяется на месте |

**Адресация.**
* Объект — числовой `id` или путь по иерархии `Root/Child`; второй из одноимённых соседей — `Name#2`. Канонический
  путь объекта — поле `path` в `scene tree`.
* Ассет — путь `Assets/…` (или `Packages/<имя>/…`), GUID из 32 hex-цифр, суб-ассет `<guid>#m0.0`; встроенные —
  `builtin:Cube`, `builtin:Red`.
* Компонент — тип (`Light`, `Light#2`), `Transform` или имя C#-класса скрипта (`Spinner`).

**Значения свойств** — JSON; голое слово читается как строка. CLI проверяет значение по описанию свойства:
* неизвестное имя свойства — `NOT_FOUND` со списком известных;
* после записи значение читается обратно; если движок прочитал бы его иначе (не тот тип, строка вместо числа),
  ничего не пишется и команда завершается с `VALIDATION_FAILED` (`--force` сохраняет то, что прочитал движок);
* выход за диапазон инспектора — предупреждение;
* в полях-ассетах `Assets/…` превращается в GUID (неизвестный путь — `NOT_FOUND`), в полях-объектах `"@Root/Child"`
  или число — в `{"$ref": id}`; поворот можно задать углами Эйлера `[x, y, z]` в градусах, цвет — `[r, g, b]`;
* поля C#-скриптов offline не проверяются (их типы известны только при запуске скриптов): значения пишутся в
  `fields`, а в `warnings` выводится предупреждение. Строки `Assets/…` в этих полях становятся `{"$asset": guid}`,
  `"@путь"` — `{"$ref": id}`.

**Проект без `.meta`.** Новый проект (`project new`) ещё не имеет `.meta`. Читающие команды и `--dry-run` не
оставляют их на диске: GUID таких ассетов выводятся как `null` с предупреждением. Записывающие команды создают
недостающие `.meta`, как редактор при открытии проекта, и сообщают об этом в `warnings`.

### Схемы, пакеты, шейдеры (offline)

| Команда | Что делает |
|---|---|
| `schema components` | типы компонентов, которые можно добавить (с семейством и `canDisable`), плюс Transform и Script |
| `schema component <TYPE>` | JSON Schema свойств: тип, `minimum`/`maximum` из диапазона инспектора, `enum`, `default`, `readOnly`, `x-zengine-kind`, `x-zengine-assetType` |
| `schema scene` | JSON Schema файлов `.scene` и `.prefab` |
| `package list` | зависимости `Packages/manifest.json`, `packages-lock.json`, подключённые пакеты, реестры |
| `package add <NAME[@VERSION]> [--registry URL]` | версия, `file:путь` или git URL; без версии — последняя из реестров; `--registry` добавляет scoped-реестр для этого пакета. После правки манифест разрешается; при ошибке он восстанавливается, и команда завершается с `RESOLVE_FAILED` |
| `package remove <NAME>` / `package resolve` | удаление зависимости / разрешение манифеста (скачивание, lock-файл, mounts) |
| `shader compile <FILE> [--entry E] [--stage vs\|ps\|cs] [--define NAME[=V]]…` | DXC, как в рендерере: заголовок свойств, `#include` с `#line`, `ZENGINE=1`. `.shader`/`.shadergraph` — вершинная и пиксельная точки входа, `.compute` — все ядра, `.hlsl` — `--stage` (и `--entry`, по умолчанию `main`). Ошибки DXC — в `errors[]` с файлом, строкой и колонкой; код 5 |
| `shader check` | все `.shader`, `.shadergraph`, `.compute` проекта (файлы `.hlsl` проверяются через шейдеры, которые их включают) |
| `shader cache clear [--dry-run]` | удаление кэша скомпилированных шейдеров (`%LOCALAPPDATA%\ZEngine\ShaderCache`) |

Без DXC (`ZENGINE_DXC`, `dxc/` рядом с `zengine`, `rust/.dxc` в рабочей копии, `PATH`) шейдерные команды
завершаются с `TOOL_MISSING`, а не с ошибкой компиляции.

Команды, которые пишут в проект или запускают редактор, отказываются работать (`PROJECT_LOCKED`), пока проект
открыт в редакторе: иначе редактор и CLI перезапишут изменения друг друга. Читающие команды и `--dry-run`
работают и при открытом редакторе: они видят сохранённые файлы, а не несохранённое состояние редактора. Править проект при открытом редакторе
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

Сцена и материал без ручной правки JSON:

```bat
zengine -p C:\Games\Demo scene create Enemy --primitive capsule --pos 3,1,0 --component Rigidbody
zengine -p C:\Games\Demo asset create material Assets/Materials/Enemy --props "{\"color\":[1,0.2,0.2]}"
zengine -p C:\Games\Demo scene component set Enemy MeshRenderer material Assets/Materials/Enemy.mat
zengine -p C:\Games\Demo scene component add Enemy EnemyAI --props "{\"speed\":4,\"target\":\"@Player\"}"
zengine -p C:\Games\Demo prefab create Enemy Assets/Prefabs/Enemy.prefab
zengine -p C:\Games\Demo scene tree --json
```

Типичный цикл агента: правка (`scene …`, `asset …`) → `scene validate` / `project validate` → `run --headless --frames N --screenshot …` (код 5
означает ошибки компиляции, их места — в `errors[]`) → `test run` → `build`.

## Изменения в editor/player

* `zengine-editor --log-file <path>`: журнал в указанный файл (раньше — только папка пользователя или `Logs/editor.log`).
* `zengine-editor --build <dir> --development-build`: development-сборка независимо от Build Settings.
* `zengine-player --log-file <path>` и `--no-audio` (без аудиоустройства — тихие автоматические прогоны).
* `zengine_core::log::set_stdout(false)` выключает копию журнала движка в stdout. `zengine` вызывает её, чтобы
  stdout содержал только результат; предупреждения и ошибки движка, записанные во время команды, попадают
  в `warnings` с префиксом `engine:`.
