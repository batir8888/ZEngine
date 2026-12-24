---
name: zengine-build
description: "Собирай и проверяй игры ZEngine для Windows, Linux, Web и Dedicated Server. Используй для Build Profiles, пакетов, тестов ZEngine.Testing, замеров bench и профилей игры. Сборка исходников движка через Cargo выполняется отдельно."
---

# Сборка игры ZEngine

## Проверь входные данные

Задай `$z` как путь к CLI из поставки с редактором и нужным плеером, `$project` как корень игры. Сначала установи фактическую цель, профиль и порядок сцен.

```powershell
& $z -p $project project info --json
& $z -p $project build profiles --json
& $z -p $project build targets --json
& $z -p $project project validate --json
```

- Проверь `scenesInBuild` и первую сцену. При пустом списке профилей не подставляй вымышленное имя Release. Выбери существующий `--profile` или явный `--target`, проверь унаследованные настройки разработки и сервера.
- При ошибке зависимостей сравни `package list`, `Packages/manifest.json` и lock-файл. Перед `package resolve` проверь источники пакетов. При прерывании сборки проверь диагностику `IPreprocessBuildWithReport`, `IPostprocessBuildWithReport` и `BuildFailedException`.
- Для тестов проекта используй `test list --platform all` и `test run --platform all --results <путь.xml>`. Без платформы запускается Edit Mode. При коде 6 разбери `data.failures` и стек. Проверь число реально выполненных тестов и фильтр.

## Собери в отдельный каталог

Пример для Windows, где `$out` — свободный абсолютный путь вне Assets. При ошибке проверь ответ команды до обращения к последнему отчёту.

```powershell
& $z -p $project build --target windows --backend coreclr --out $out --json
if ($LASTEXITCODE) { throw 'Build failed' }
& $z -p $project build report --json
```

| Цель | Что проверить |
|---|---|
| Windows или Linux | Для CoreCLR при кросс-сборке нужен `players/<rid>/`. Linux с Windows поставляется в tar.gz для сохранения прав запуска. NativeAOT (`--backend aot`) доступен на целевой ОС. Для ошибок отражения проверь сгенерированный `Library/AotBuild/rd.xml`. |
| Web | Используй `--target web` с плеером `players/web/` или `players/web-mt/` согласно профилю. Отдавай результат по HTTP. Проверь загрузку `game.pak` и `_framework/`, консоль и первый интерактивный кадр. Если пропадают типы, вызываемые через reflection, проверь ILLink и точечные исключения `Assets/link.xml`. |
| Dedicated Server | `--server` исключает рендер, звук, текстуры и шрифты. Проверь старт по журналу и работу тиков с `ZENGINE_SERVER` и `Application.isBatchMode`. |

Запусти именно созданную сборку на доступной целевой платформе. Сравни её первую сцену, ввод и загрузку ассетов с проектом. Укажи каталог или архив, профиль, целевую ОС и результат запуска. Если доступна только кросс-сборка, отдели результат упаковки от проверки на устройстве.

Для интерактивной сборки проверь первое меню до нажатия Escape. По умолчанию `defaultCursorLocked=true` и `defaultCursorVisible=false`. Меню с мышью должно освободить и показать курсор. В редакторе Escape может сделать это за игру. В настольном плеере при потере фокуса ОС получает свободный видимый указатель, а при возврате применяется запрошенный игрой режим. Проверь возврат после смены окна. В Web запрос Pointer Lock может ждать пользовательского жеста. Проверь первый клик, выход из захвата и повторный вход в браузере.

## Диагностика производительности

В `bench run` по умолчанию используются готовые сборки скриптов. После правок C# укажи `--compile`. Сравнивай одинаковые сцены, разрешение, прогрев и число кадров на свободной машине.

```powershell
& $z -p $project bench run --compile --scene $scene --size 1280x720 --warmup 120 --frames 600 --out $candidate --json
& $z bench compare $baseline $candidate --threshold 5 --json
```

Для шумных результатов чередуй варианты и сравнивай медианы, p95 и p99. Чтобы найти причину, сними `profile recording --out <файл.zprof.json>` в работающем редакторе или добавь `--session <имя> --game` для плеера. В плеере `profile capture` возвращает уже накопленные выборки. Записывай после воспроизведения проблемы.
