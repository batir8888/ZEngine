# Командная строка `zengine`

`zengine` — единая утилита для разработчиков, CI и ИИ-агентов. Она работает с файлами проекта напрямую
(`project …`, `scene …`, `prefab …`, `asset …`, `schema …`, `package …`, `shader …`), запускает
`zengine-editor` / `zengine-player` дочерним процессом (`build`, `test run`, `scripts exec`, `run`,
`editor script`) или управляет запущенным редактором через его сервер управления (`editor …`, `play …`, `profile …`,
`--live`) и переводит результат в общий формат. Команды на C#-коде проекта (`scripts compile/eval`, `cmd …`,
`schema script/api`) выполняются в запущенном редакторе, а без него — в скрытом редакторе, который CLI запускает
на один вызов.

План и его история — в [CLI-PLAN.md](CLI-PLAN.md) (реализованы все пять этапов). Справочник всех команд и флагов —
[CLI-REFERENCE.md](CLI-REFERENCE.md): он генерируется `zengine commands --markdown`, тест проверяет, что он актуален.
Агентам: `zengine skill show` печатает инструкцию, `zengine skill install` кладёт её в проект.
В [каталоге скиллов](../tools/skills/README.md) собраны инструкции для работы с проектами ZEngine, включая [создание игры](../tools/skills/zengine-game/SKILL.md), [проверку управления и интерфейса в плеере](../tools/skills/zengine-playtest/SKILL.md) и [моделирование](../tools/skills/zengine-modeling/SKILL.md).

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
* `zengine commands --json` — машиночитаемый манифест: все команды, их аргументы, режим (`offline`/`batch`/`launch`/`live`),
  пишет ли команда в проект, может ли она работать через редактор (`live`, метод сервера `rpc`), возможные ошибки
  и таблица кодов выхода.

## Коды выхода

| Код | Токен (`errors[0].code`) | Значение | Повторять? |
|---|---|---|---|
| 0 | — | успех | — |
| 1 | `INTERNAL`, `ALREADY_EXISTS`, `TOOL_MISSING`, `RUN_FAILED`, `CHECKS_FAILED`, `RESOLVE_FAILED`, `UNSAVED_CHANGES` | общая ошибка; уточняет токен (`UNSAVED_CHANGES` — в редакторе несохранённая сцена: `editor stop --save`/`--force`) | нет |
| 2 | `USAGE` | неверная командная строка | нет |
| 3 | `PROJECT_NOT_FOUND`, `PROJECT_INVALID` | нет проекта / проект повреждён или новее редактора | нет |
| 4 | `PROJECT_LOCKED` | проект открыт в редакторе (для записи `scene`/`prefab`/`asset`/`project settings` — в редакторе без сервера управления) | после закрытия редактора (или запуска его с `--remote` — для этих записей) |
| 5 | `COMPILE_ERRORS` | скрипты или шейдеры не компилируются; диагностика в `errors[]` и `data.diagnostics` | нет |
| 6 | `TESTS_FAILED` | тесты выполнены, есть упавшие | нет |
| 7 | `BUILD_FAILED` | сборка плеера не удалась | нет |
| 8 | `UNREACHABLE`, `REMOTE_DISABLED` | редактор не запущен или не отвечает / открыт, но его сервер управления выключен | да |
| 9 | `TIMEOUT` | истёк `--timeout`, процесс остановлен | да |
| 10 | `VALIDATION_FAILED` | проверка нашла ошибки; движок прочитал бы значение свойства иначе; на удаляемый ассет есть ссылки | нет |
| 11 | `NOT_FOUND` | нет такой настройки, метода, файла, объекта, компонента, свойства, ассета | нет |

Агентам стоит ветвиться по токену, а не по тексту сообщения: токены не переименовываются.

## Общие флаги

| Флаг | Назначение |
|---|---|
| `-p, --project <DIR>` | проект; по умолчанию `ZENGINE_PROJECT`, затем текущая папка или ближайший родитель с проектом |
| `--format`, `--json`, `-q` | формат и подробность вывода |
| `--timeout <SECONDS>` | предельное время дочернего editor/player, одного вызова живого редактора (по умолчанию 120 с) и ожидания `--wait` (код 9) |
| `--log-file <PATH>` | файл журнала дочернего процесса |
| `--editor <EXE>`, `--player <EXE>` | путь к `zengine-editor` / `zengine-player` (`ZENGINE_EDITOR`, `ZENGINE_PLAYER`); по умолчанию рядом с `zengine`, затем `PATH` |
| `--live` | выполнить команду `scene`/`prefab`/`asset`/`model`/`project`/`scripts`/`cmd`/`schema`/`test list`/`profile` в запущенном редакторе (его открытая сцена, несохранённое состояние); у других команд — `USAGE` |
| `--game` | выполнить команду `scene`/`prefab instantiate`/`profile` в игре, запущенной `zengine run --remote` (правка сцены не сохраняется) |
| `--session <NAME>` | имя изолированной сессии плеера (`ZENGINE_SESSION`, `Temp/ZEngineRemote.player.<NAME>.json`, `Logs/player.<NAME>.log`) |
| `--agent <ID>` | идентификатор агента (`ZENGINE_AGENT`, заголовок `X-ZEngine-Agent` для блокировок, событий, выборочного undo и `checkOnly`) |
| `--if-match-rev <REV>` | оптимистичная проверка ревизии сцены (`ZENGINE_IF_MATCH_REV`, заголовок `X-ZEngine-If-Match-Rev`) |

## Команды

| Команда | Режим | Что делает |
|---|---|---|
| `version` | offline | версии CLI, редактора, формата проекта, interop скриптов |
| `commands [--markdown]` | offline | манифест команд и кодов выхода; `--markdown` — справочник ([CLI-REFERENCE.md](CLI-REFERENCE.md)) |
| `doctor` | offline | редактор, плеер, .NET, `ZEngine.dll`, DXC, версия и блокировка проекта |
| `completion <shell>` | offline | скрипт автодополнения (bash, zsh, fish, powershell, elvish) |
| `project new <DIR> [--name N] [--empty\|--multiplayer]` | offline | Новый проект. `--empty` убирает шаблонные скрипты и Physics.scene, `--multiplayer` создаёт [пример Arena с клиентом, сервером и общими типами ECS](MULTIPLAYER.md). |
| `project info` | offline/live | имя, версии, сцены, build-сцены, пакеты, открыт ли в редакторе, сервер управления |
| `project settings get [KEY]` | offline/live | `ProjectSettings.json` целиком или по пути ключа (`gravity`, `buildScenes.0.path`, `layers.8`) |
| `project settings set KEY VALUE [--dry-run] [--force]` | offline/live | VALUE — JSON (строку можно без кавычек). Если движок прочитает значение иначе (тип, диапазон), команда ничего не пишет и завершается с `VALIDATION_FAILED`; `--force` записывает всё равно. При открытом редакторе с сервером правка идёт через него, и он сразу перечитывает настройки |
| `project validate` | offline | дубли и битые GUID в `.meta`, ссылки на отсутствующие ассеты и объекты (`{"$ref": id}`, `parent`), существование start/build-сцен |
| `project upgrade [--dry-run]` | offline | обновление формата проекта до версии редактора |
| `project clean --library\|--temp\|--logs\|--all [--dry-run]` | offline | удаление генерируемых папок |
| `project open [--scene S]` | launch | открыть проект в окне редактора (с сервером управления, `--remote`) и сразу вернуться |
| `build [--profile NAME] [--out DIR] [--development] [--target windows\|linux\|web] [--backend coreclr\|aot] [--server]` | batch | сборка плеера; `data` — `Library/LastBuildReport.json`. `--profile` выбирает профиль из `buildProfiles`, а `--target`, `--backend` и `--server` заменяют его настройки на эту сборку. Другая ОС берёт плеер, ZEngine.dll, рантайм .NET и DXC из `players/<rid>/` редактора (нет их — `BUILD_FAILED` с путём); `--backend aot` — NativeAOT, только под ОС этой машины; `--server` — выделенный сервер (`boot.json`, без текстур, звука и шрифтов) |
| `build report` | offline | последний отчёт сборки |
| `build targets` | offline | доступные цели и бэкенды: ОС этой машины (coreclr, aot) и другая, если у редактора есть `players/<rid>/` (coreclr) |
| `build profiles` | offline | список профилей сборки из `ProjectSettings.json` и активный профиль |
| `test run [--platform edit\|play\|all] [--filter TEXT] [--results FILE]` | batch | тесты проекта; `data.summary` и `data.failures` с сообщениями и стеком, NUnit XML на диске |
| `test list [--platform edit\|play\|all] [--filter TEXT]` | batch/live | тесты: `id`, `fullName`, класс, сборка, `mode`, категории, `ignored` (в открытом редакторе — через него, как команды C#-кода) |
| `scripts exec <Namespace.Class.Method>` | batch | статический метод editor-кода (`--execute-method`) |
| `scripts compile`, `scripts eval`, `scripts new`, `scripts solution`, `cmd list/run`, `schema script/api` | batch/live, offline | C#-код проекта — см. раздел ниже |
| `run [--headless --frames N] [--screenshot PNG] [--size WxH] [--scene S] [--server] [--env K=V]…` | batch | игра в плеере. Скрипты по умолчанию компилируются заново (`--no-compile` — взять собранные), headless-запуск идёт без звука (`--audio` включает). `data.logErrors` — ошибки из журнала игры |
| `run --remote [--remote-port N] [--headless]…` | launch | игра с сервером управления: команда возвращается, когда игра нарисовала первый кадр, а игра работает дальше (см. «Запущенная игра») |
| `bench run [--scene S]… [--frames N] [--warmup N] [--out DIR] [--size WxH] [--compile]` | batch | бенчмарк: каждая сцена в плеере без окна (`--bench`), по JSON на сцену в `--out` (по умолчанию `Logs/Bench/<дата-время>`): кадр `avg`/`p95`/`p99`/`max`/`fps`, загрузка, память, управляемые аллокации, треки профайлера |
| `bench compare <BASE> <NEW> [--threshold PCT] [--fail-on-worse]` | offline | сравнение двух прогонов (папок или файлов) — порт `tools/bench/compare.py`: те же метрики, меньше — лучше (кроме fps), изменение больше порога шума (5 %) — `better`/`worse`; `--fail-on-worse` — код 1 `CHECKS_FAILED` при ухудшении |
| `skill show` / `skill install [--target claude\|agents-md] [--dir DIR] [--force] [--dry-run]` | offline | инструкция для ИИ-агентов (правила, коды, адресация, циклы «правка → compile → run»): печать или запись в проект — `.claude/skills/zengine/SKILL.md` (skill Claude Code) или раздел `AGENTS.md` между метками `zengine-cli:begin/end` (остальной текст файла не трогается) |
| `editor script <FILE> [--window] [--scene S]` | batch | test-script редактора (`{"steps":[...]}`) в скрытом окне; `data.screenshots` — записанные снимки |

### Сцены, префабы, ассеты (offline/live)

Команды `scene …` и `prefab …` работают со сценой `--scene <Assets/….scene или GUID>`, по умолчанию — со
`startScene` проекта (в живом редакторе — с открытой сценой). Сцена загружается через систему префабов (экземпляры подтягивают свои ассеты, как в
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
| `lighting bake [SCENE] [--samples N] [--lightmap-samples N] [--bounces N] [--max-bounced L]` | Lighting > Generate Lighting без редактора: зонды ProbeVolume и лайтмапы статичных объектов сцены запекаются на GPU в `<папка сцены>/<имя сцены>/LightingData.lighting`, сцене ставится ссылка на файл. `--samples` — лучей на зонд (по умолчанию 2048), `--max-bounced` — предел отражённого света в луче зонда (0 — без предела). Нечего запекать — код 11 `NOT_FOUND`; открытый в редакторе проект — `PROJECT_LOCKED` |
| `model new\|from-asset\|build\|brush\|history\|op\|batch\|modifier\|sculpt\|remesh\|boolean\|uv\|bake\|lod\|rig\|describe\|calibrate\|fit\|inspect\|measure\|schema\|validate-recipe\|explain\|repair\|diff\|preview\|check\|sheet\|pbr-sheet\|export\|pack\|optimize` | 3D-моделирование `.zmodel` (offline и `--live` с автообновлением сцены редактора; документация — [zengine-modeling](../tools/skills/zengine-modeling/SKILL.md)): BMesh-операции, процедурное моделирование, слои материалов, кисти, история, калибровка и подгонка по референсам, измерения, ремонт, дифф, предпросмотр, проверка, упаковка в бюджет draw calls/атласов (`pack`), оптимизация под бюджеты (`optimize`), CPU- и GPU PBR-листы, экспорт в `.glb` |

Без DXC (`ZENGINE_DXC`, `dxc/` рядом с `zengine`, `rust/.dxc` в рабочей копии, `PATH`) шейдерные команды
завершаются с `TOOL_MISSING`, а не с ошибкой компиляции.

**Проект открыт в редакторе.** Читающие команды и `--dry-run` работают с сохранёнными файлами; с `--live` они идут
в редактор и видят его несохранённое состояние. Записывающие команды `scene`/`prefab`/`asset`/`project settings`
при открытом редакторе с сервером управления выполняются в нём (в `data` — `"live": true`, правка сцены — шаг Undo
и `"saved": false`, сохраняет `zengine editor save`), а без сервера завершаются с `PROJECT_LOCKED` и подсказкой.
Так CLI и редактор не перезаписывают файлы друг друга. `build`, `test run`, `scripts exec`, `editor script` и
`package …` при открытом редакторе по-прежнему отказываются работать.

## C#-код проекта

Компиляции, фрагментам кода и `[CliCommand]` нужен .NET-рантайм редактора. Если редактор открыт с сервером
управления (или передан `--live`), команда выполняется в нём: видит его загруженный код и открытую сцену, правка
сцены — один шаг Undo `Agent: <метод>`. Если редактор открыт без сервера — `PROJECT_LOCKED`. Если редактора нет,
CLI запускает скрытый `zengine-editor --project P --rpc <метод> --rpc-params @файл --rpc-result файл`: он открывает
проект (и компилирует скрипты), выполняет метод тем же кодом, что и сервер, пишет ответ JSON-RPC и выходит. Изменения
сцены в таком редакторе не сохраняются — в `warnings` об этом сказано, `data.sceneDirty: true`.

| Команда | Метод | Что делает |
|---|---|---|
| `scripts compile --server` или `--client` [`--strict`] | offline | [Отдельная компиляция DLL](MULTIPLAYER.md) для текущей ОС без редактора и упаковки. В `data.role` и `data.output` возвращаются роль и каталог сборки. |
| `scripts compile [--platform editor\|windows\|linux] [--strict] [--check-only]` | `scripts.compile` | компиляция; `data.diagnostics` — **все** ошибки и предупреждения `{file, line, col, endLine, endCol, severity, id, message, assembly}`, ошибки первыми (текст журнала обрезается на 100, список — нет); ошибки также в `errors[]`; код 5. Предупреждения сборок, не изменившихся с прошлой компиляции, тоже входят в список, поэтому `--strict` (предупреждения — ошибки) стабилен. `editor` — сборки редактора (в живом редакторе — фоновая компиляция, ответ после загрузки нового кода; в Play Mode — `USAGE`); `--check-only` проверяет сборку в `Temp/ScriptCheck/<agentId>` без замены живых сборок; `windows`/`linux` — define-символы плеера, в `Temp/ScriptCheck/<платформа>`, сборки редактора не трогаются |
| `scripts eval <CODE>` / `--file F` | `scripts.eval` | C# в редакторе на главном потоке. Выражение (`1 + 2`) или операторы, последняя строка которых — выражение без `;` или которые делают `return`; ведущие `using` допустимы, `ZEngine`, `ZEngineEditor`, `System.Linq` и др. подключены. Типы проекта — те самые, что загрузил редактор (`FindObjectsByType<MyScript>` находит живые объекты). `data.result` — значение в JSON (объекты движка — `{type, name, id}`), `data.type`, `data.text`; записи журнала — в stderr (`data.logs` в живом режиме). Ошибка компиляции фрагмента — код 5, место — `eval(строка,колонка)`; исключение — `RUN_FAILED` с `data.exception` |
| `scripts new <NAME> [--template T] [--dir DIR] [--dry-run]` | `scripts.new` | скрипт из шаблона Create > Scripting: `monobehaviour` (по умолчанию), `empty`, `interface`, `edit-mode-test`, `play-mode-test`, `scriptableobject`, `assembly-definition`, `test-assembly` или шаблон `Assets/ScriptTemplates`; файл и `.meta`, по умолчанию в `Assets/Scripts` (тесты Edit Mode — в `Assets/Editor/Tests`, чтобы `test run` их запускал; Play Mode — в `Assets/Tests`) |
| `scripts solution` | — | `.csproj` на каждую сборку скриптов, `.sln` и `.slnx` для IDE (offline; нужен `ZEngine.dll`) |
| `cmd list` | `cmd.list` | методы `[CliCommand]` editor-кода: имя, описание, аргументы со схемой (`required`, `default`, `schema.type`, `schema.csharpType`) |
| `cmd run <NAME> [--arg NAME=VALUE]… [--args JSON]` | `cmd.run` | вызов; VALUE — JSON или строка. `data.result` — возвращённое значение в JSON. Неизвестная команда — `NOT_FOUND`, неверный или лишний аргумент — `USAGE`, исключение — `RUN_FAILED`; при ошибках компиляции — `COMPILE_ERRORS` (команды не загружены) |
| `schema script <CLASS>` | `schema.script` | JSON Schema сериализуемых полей MonoBehaviour или ScriptableObject (тип, `default`, диапазон `[Range]`, `enum`, `x-refType`, `x-assetType`) — то, что принимает `scene component set` |
| `schema api [--project-code] [--filter TEXT] [--out FILE]` | `schema.api` | публичный C# API движка (и скриптов проекта): типы, конструкторы, поля, свойства, события, методы с сигнатурами — тот же формат, что `tools/apidocs/apidump` (`api.json`) |

**Свои команды.** Статический метод editor-кода (папка `Editor` или editor-only assembly definition) с атрибутом
`[CliCommand]` становится командой CLI:

```csharp
using ZEngine;
using ZEngineEditor;

public static class LevelTools
{
    [CliCommand("level.spawn", "Creates spinning cubes")]
    static List<string> Spawn([CliArg("How many")] int count, float speed = 45f, float3 start = default) { ... }
}
```

```bat
zengine cmd run level.spawn --arg count=3 --arg start=1,0,0
```

Аргументы принимают строки, числа, `bool`, enum по имени, `float2/3/4`, `quaternion`, `Color` (`[x, y, z]` или
`"x,y,z"`), массивы, `List<T>` и объекты (System.Text.Json); параметр со значением по умолчанию необязателен,
`[CliArg(name: …)]` переименовывает аргумент. Возвращаемое значение (или `null` для `void`) приходит в
`data.result`. Метод выполняется на главном потоке редактора; незавершённый `Task` — ошибка. Неверные объявления
(не static, дубли имён) перечисляются в `warnings` у `cmd list`.

## Живой редактор (сервер управления)

Сервер управления живёт в Rust-ядре редактора, поэтому отвечает и тогда, когда C#-скрипты не компилируются.
Он слушает только `127.0.0.1` на случайном порту и включается явно (NFR-SEC-04): флагом `zengine-editor --remote
[--remote-port N]` (его передают `zengine editor start` и `zengine project open`) или настройкой
**Preferences > General > Allow local agents** (по умолчанию выключена). В пакетных режимах (`--build`,
`--run-tests`…) сервера нет.

| Команда | Метод | Что делает |
|---|---|---|
| `editor start [--headless] [--scene S] [--wait] [--port N]` | — | запускает редактор с сервером и ждёт, пока он ответит (`--wait` — пока проект открыт и скрипты скомпилированы); `data` — как у `editor status`, плюс `alreadyRunning`. Журнал — `Logs/editor.log` проекта (`--log-file`). Headless-редактор не трогает раскладку, настройки и список проектов пользователя |
| `editor status [--wait]` | `editor.status` | `compileState` (`ok`/`errors`/`compiling`, при ошибках — полный список `diagnostics`, как у `scripts compile`), `ready`, `playMode`, `openScene`, `dirty`, `blockedByDialog`/`dialog`, `undo`, `selection`, `customCommandsLoaded` (скрипты скомпилированы и загружены — команды `[CliCommand]` доступны); без редактора — `running: false` |
| `editor stop [--save\|--force]` | `editor.quit` | закрывает редактор и ждёт, пока процесс, discovery-файл и блокировка проекта исчезнут; несохранённая сцена без флага — `UNSAVED_CHANGES` |
| `editor logs [--follow] [--level L] [--since SEQ] [--limit N]` | `editor.logs` | записи журнала с номерами `seq` (`data.last` — для следующего `--since`); `--follow` печатает новые до выхода редактора или `--timeout`; без редактора — конец `Logs/editor.log` |
| `editor screenshot <PNG> [--view scene\|game]` | `editor.screenshot` | снимок окна редактора после следующего кадра |
| `editor command "<CMD>"` | `editor.command` | команда автоматизации (`play`, `save`, `open-scene:…`, `tool:…` — как шаг `command` у `editor script`); без структурированного результата, неизвестная — `NOT_FOUND` |
| `editor undo [--scene S]` / `redo [--scene S]` / `save [--all]` / `select <OBJ>…` | `editor.undo/redo/save/select` | `--all` сохраняет и настройки проекта; с `--agent` `undo`/`redo` выборочно откатывают правку этого агента, `--scene` выбирает сцену из кэша |
| `scene open <SCENE> [--save\|--force]` / `scene save [PATH]` | `scene.open/save` | открыть сцену / сохранить (или «сохранить как») |
| `scene batch <OPS\|@FILE> [--scene S] [--label L] [--defer-save] [--dry-run]` | `batch.apply` | атомарно выполнить до 256 операций `{method, params?}` над сценой одним шагом Undo |
| `scene shard [--scene S] [--no-prune]` / `scene merge-shards [--scene S] [--no-save] [--dry-run]` | `scene.shard` / `scene.merge_shards` | разделить сцену на шарды подкорней (`<scene>.d/`) или собрать обратно с проверкой уникальности ID |
| `agent register/heartbeat/unregister/list/events` | `agent.*` / `events.poll` | реестр активных агентов и поток событий изменений рабочей области (работает вне главного потока) |
| `lease acquire/renew/release/list` | `lease.*` | TTL-блокировки областей (`scene:<path>[#<obj>]`, `asset:<path>`, `settings[:<key>]`, `scripts`) |
| `multiplayer start [--players 1..8] [--headless] [--peer-hosted] [--port N] [--wait]` | `multiplayer.start` | [Группа виртуальных игроков](MULTIPLAYER.md) с отдельным сервером или координатором. Сцена должна быть сохранена. |
| `multiplayer status` / `stop [--index N]` | `multiplayer.status` / `multiplayer.stop` | Процессы и сессии группы. Остановка по номеру игрока от 1 или всей группы без флага. |
| `play start` / `stop` / `pause` / `resume` / `step [N]` / `status` | `play.*` | Play Mode; `play start` при ошибках компиляции — `COMPILE_ERRORS` |
| `profile capture [--frames N] [--out CSV]` | `profile.capture` | выборки профайлера (CSV); работает в редакторе и с `--game` в плеере (плеер возвращает текущие выборки сразу) |
| `profile trace --out JSON` | `profile.trace` | экспорт последних CPU- и GPU-пролётов в формат Chrome Trace / Perfetto JSON (редактор и `--game`) |
| `profile recording --out JSON` | `profile.recording` | сохранение снимка истории профайлера в `.zprof.json` (редактор и `--game`) |
| `profile compare <BASE> <NEW>` | — | офлайн-сравнение двух файлов `.zprof.json` (avg, p95, p99, GPU и дельты дорожек) |
| `profile memory` | `memory.live` | живое потребление RAM, разбивка GPU-памяти по категориям и теги нативной памяти (редактор и `--game`) |
| `profile rdoc-capture` | `render.rdoc_capture` | запуск захвата кадра в RenderDoc (если RenderDoc подключён к процессу; редактор и `--game`) |

Команды `scene`, `prefab`, `asset` и `project info/settings` с `--live` вызывают методы `scene.*`, `object.*`,
`component.*`, `prefab.*`, `asset.*`, `project.*` (соответствие — поле `rpc` в `zengine commands --json`). Это тот же
код, что и offline (крейт `zengine-remote`), поэтому `data`, предупреждения и ошибки совпадают. Особенности:
* правка открытой сцены — один шаг Undo с именем `Agent: <метод>` (`editor undo` его откатывает); `--dry-run`
  ничего не меняет, а неудавшаяся правка возвращает сцену как было;
* `--scene` с другой, не открытой сценой правит её файл, как offline (`"saved": true`, без Undo);
* в Play Mode правка сцены без `--live` отклоняется (`USAGE`: она пропала бы при остановке), с `--live` — вносится
  в играющую сцену.

**Протокол** — для агентов без `zengine`:
* `Temp/ZEngineRemote.json` = `{pid, port, token, kind: "editor", version, project, startedAt}`; файл удаляется при
  выходе, файл с мёртвым `pid` — устаревший;
* `POST http://127.0.0.1:<port>/rpc` с заголовком `Authorization: Bearer <token>`, тело — JSON-RPC 2.0 с
  параметрами по имени: `{"jsonrpc": "2.0", "id": 1, "method": "scene.tree", "params": {"depth": 1}}`;
  запросы с заголовком `Origin` (из браузера) отклоняются;
* `result` = `{data, warnings, human}`; `error` = `{code, message, data: {token, exitCode, …}}`, где `token` и
  `exitCode` — те же, что у CLI (`code` = −32000 − exitCode, −32602 — неверные параметры, −32601 — нет метода);
* `rpc.discover` — список методов с параметрами (по образцу OpenRPC, включая расширения для совместной работы агентов); `editor.status` и `editor.logs` отвечают
  и пока главный поток занят (компиляция, модальный диалог): `updatedMsAgo` показывает возраст снимка состояния.

### Совместная работа нескольких агентов

Если несколько агентов работают с одним редактором или проектом одновременно:
* `--agent <ID>` / `ZENGINE_AGENT=<id>` — идентификатор агента (передаётся заголовком `X-ZEngine-Agent` или параметром `agentId`);
* `--if-match-rev <REV>` / `ZENGINE_IF_MATCH_REV=<rev>` — оптимистичная проверка ревизии сцены (заголовок `X-ZEngine-If-Match-Rev` или параметр `ifMatchRev`);
* `--session <NAME>` / `ZENGINE_SESSION=<имя>` — изоляция параллельных экземпляров плеера (`Temp/ZEngineRemote.player.<имя>.json`, `Logs/player.<имя>.log`);
* готовые команды CLI и соответствующие методы JSON-RPC сервера управления:
  * `scene batch <OPS|@FILE>` (`batch.apply`) — атомарный пакет до 256 операций над сценой (с `--dry-run`, `--defer-save`, `--label`, `--scene`);
  * `lease acquire/renew/release/list` (`lease.*`) — временные блокировки областей (TTL 5–3600 с);
  * `agent register/heartbeat/unregister/list` (`agent.*`) — реестр активных агентов;
  * `agent events` (`events.poll`) — кольцевой поток событий (`--since`, `--limit`, `--kind`, `--exclude-self`);
  * `scene shard` / `scene merge-shards` (`scene.shard` / `scene.merge_shards`) — разделение и слияние шардированных сцен;
  * `scripts compile --check-only` (`checkOnly: true`) — изолированная проверка компиляции в `Temp/ScriptCheck/<agentId>` без замены живых сборок;
  * `editor undo/redo [--scene S]` с `--agent` — выборочный откат/повтор по агенту; ревизии по секциям в `project.settings.get`/`set`.

## Запущенная игра

`zengine run --remote` запускает плеер с флагом `--remote`: игра слушает `127.0.0.1` со своим discovery-файлом
`Temp/ZEngineRemote.player.json` (рядом с файлом редактора, так что редактор и игра работают одновременно). Без
`--frames` headless-игра идёт в реальном времени (60 кадров/с), пока её не остановят. Выделенный сервер
(`run --remote --server`) отвечает так же, только без снимков.

| Команда | Метод | Что делает |
|---|---|---|
| `player status` | `player.status` | сцена, кадр, время, `playMode` (`playing`/`paused`), размер кадра; без игры — `running: false` |
| `player logs [--level L] [--since SEQ] [--limit N]` | `player.logs` | журнал игры (без игры — конец `Logs/player.log`) |
| `player screenshot <PNG>` | `player.screenshot` | снимок следующего кадра |
| `player pause` / `resume` / `step [N]` | `player.pause/step` | пауза и пошаговое выполнение |
| `player input [--key K] [--down true\|false] [--mouse-x X] [--mouse-y Y] [--mouse-delta-x DX] [--mouse-delta-y DY] [--mouse-button B] [--wheel W] [--text T] [--reset]` | `player.input` | ввод клавиатуры, мыши (включая относительную дельту для заблокированного курсора), колеса и текста в запущенную игру; без `--down` с `--key` — одиночное нажатие на кадр |
| `player stop` | `player.quit` | выход (как `Application.Quit`), ждёт завершения процесса |
| `scene tree/get/find/create/delete/rename/reparent/duplicate/set-active/set-tag/component …`, `prefab instantiate` с `--game` | `scene.tree`, `object.*`, `component.*`, `prefab.instantiate` | тот же код, что offline и в редакторе, на играющей сцене; ничего не сохраняется, Undo нет, `--dry-run` и `--scene` не поддерживаются |

Сервер управления плеера также обрабатывает команды профайлинга напрямую (`zengine profile capture/trace/recording/memory/rdoc-capture --game`; с `--session` / `ZENGINE_SESSION` можно запускать несколько плееров параллельно).

Для уже запущенной сборки с `--remote` укажите через `-p` каталог с `game.pak`.
Исходный проект для команд `player`, запросов к сцене и профилирования с `--game` не требуется.
Если при запуске задано имя сессии, передавайте его и в CLI.

```bat
zengine -p C:\Games\Demo\Windows player status --session test
zengine -p C:\Games\Demo\Windows profile capture --game --session test --out C:\Games\Demo\Temp\frame.csv
```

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

Типичный цикл агента: правка (`scene …`, `asset …`, `.cs`-файлы) → `scripts compile` (код 5 — ошибки, их места в
`errors[]`) → `scene validate` / `project validate` → `run --headless --frames N --screenshot …` → `test run` → `build`.

Игра и производительность:

```bat
zengine -p C:\Games\Demo run --remote --headless
zengine -p C:\Games\Demo scene component set Player Rigidbody mass 5 --game
zengine -p C:\Games\Demo player step 30
zengine -p C:\Games\Demo player screenshot C:\Temp\frame.png
zengine -p C:\Games\Demo player stop
zengine -p C:\Games\Demo bench run --scene Assets/Scenes/Main.scene --out C:\Temp\bench\new
zengine bench compare C:\Temp\bench\base C:\Temp\bench\new --fail-on-worse
```

C#-код:

```bat
zengine -p C:\Games\Demo scripts new EnemyAI
zengine -p C:\Games\Demo scripts compile --strict
zengine -p C:\Games\Demo scripts eval "Object.FindObjectsByType<Light>(FindObjectsSortMode.None).Length"
zengine -p C:\Games\Demo schema script EnemyAI
zengine -p C:\Games\Demo cmd list
zengine -p C:\Games\Demo cmd run level.spawn --arg count=3
```

С живым редактором:

```bat
zengine -p C:\Games\Demo editor start --headless --wait
zengine -p C:\Games\Demo scene tree --live
zengine -p C:\Games\Demo scene component set "Main Camera" Camera fieldOfView 42
zengine -p C:\Games\Demo editor undo
zengine -p C:\Games\Demo editor screenshot C:\Temp\editor.png --view game
zengine -p C:\Games\Demo editor status --json
zengine -p C:\Games\Demo editor stop --save
```

## Изменения в editor/player

* `zengine-editor --log-file <path>`: журнал в указанный файл (раньше — только папка пользователя или `Logs/editor.log`).
* `zengine-editor --remote [--remote-port N]` и настройка Preferences > Allow local agents: сервер управления (см. выше).
  Очередь вызовов разбирается раз в кадр (до 8 мс), вызов будит простаивающий редактор.
* `zengine-editor --build <dir> [--build-profile <name>] --development-build`: выбор профиля и development-сборка независимо от активного профиля.
* `zengine-editor --project <dir> --rpc <метод> [--rpc-params <json|@файл>] [--rpc-result <файл>]`: метод сервера
  управления на C#-коде проекта (`scripts.*`, `cmd.*`, `schema.script/api`) без окна; ответ JSON-RPC — в файл (или
  stdout), код выхода — как у `zengine`.
* Компилятор скриптов пишет все ошибки и предупреждения каждой сборки в манифест `Assemblies.json`
  (`diagnostics` у сборки и общий список для ошибок раскладки); текст для журнала — ошибки первыми, до 100 строк.
* `tools/apidocs/apidump` вызывает дампер API из `ZEngine.dll` (`ZEngine.ApiDump`) — тот же, что `zengine schema api`.
* `zengine-player --log-file <path>` и `--no-audio` (без аудиоустройства — тихие автоматические прогоны).
* `zengine-player --remote [--remote-port N] [--session <имя>]`: сервер управления в игре и выделенном сервере (см. «Запущенная игра»).
* `zengine-player --fullscreen-mode exclusive|borderless|maximized|windowed` (или `0..3`): явный режим окна при старте игры.
* `zengine-editor --build <dir> --build-target windows|linux|web --scripting-backend coreclr|aot --server-build`: цель, бэкенд и вид сборки вместо активного профиля Build Profiles.
* `zengine_core::log::set_stdout(false)` выключает копию журнала движка в stdout. `zengine` вызывает её, чтобы
  stdout содержал только результат; предупреждения и ошибки движка, записанные во время команды, попадают
  в `warnings` с префиксом `engine:`.
