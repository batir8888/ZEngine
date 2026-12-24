# Проверка, измерения, история, ремонт и тесты

Справочник по верификации, отладке и истории моделей `.zmodel` (`M-78–M-88`, `M-108`, `M-109`), а также набору тестов и границам области `zengine-model`.

## 1. JSON Schema и проверка рецепта (`M-85`, `M-109`)

```powershell
& $z model schema --format human | Set-Content -Encoding utf8 "$project/recipe.schema.json"
& $z model validate-recipe $recipe --json
& $z model validate-recipe '{"schema_version":1,"steps":[{"op":"new_part","name":"Panel","primitive":{"kind":"cube","siez":[1,1,1]}}]}' --json
```

- `schema` строит JSON Schema из типов `Recipe` и `RecipeStep` (`$defs.RecipeStep.oneOf` содержит все варианты по `op`). `--format human` — чистая схема, `--json` — в `data`.
- `schema_version` необязательно (поддерживается версия `1`, неизвестная отвергается).
- `validate-recipe` принимает файл, `@файл` или JSON: сначала проверяет поля/типы (с подсказками вроде `siez` → `size`), затем исполняет шаги в памяти без сохранения модели. Проверяй `data.passed`, `checked_steps` и `issues`.

## 2. Инспекция области сетки (`M-78`)

```powershell
& $z -p $project model inspect $model --part Plate --opts '{"faces":{"ids":[0]},"limit":8}' --json
& $z -p $project model inspect $model --part Plate --opts '{"edge":0}' --json
```

Возвращает грани с соседями, атрибутами, допустимыми операциями, сведения о рёбрах и вершинах и `focus` (`loop` и `ring`). Номера относятся к базовой сетке до модификаторов, координаты локальные. `faces` принимает любой `FaceQuery` (`tag`, `near`+`radius`, `facing`, `grow`, `expect`). Пагинация через `next_offset` → `offset`, `limit` 1–512.

## 3. Измерения и условия качества (`M-79`, `M-88`)

```powershell
$queries = '[{"kind":"volume","part":"Plate"},{"kind":"coaxial","a":{"part":"Fastener"},"b":{"part":"Plate","cutter":0},"span_m":0.14}]'
& $z -p $project model measure $model --opts $queries --json
$checks = '{"conditions":[{"name":"Screw seating","measure":{"kind":"coaxial","a":{"part":"Fastener"},"b":{"part":"Plate","cutter":0},"span_m":0.14},"max":0.001}]}'
& $z -p $project model check $model --opts $checks --json
```

`measure --opts` принимает запрос, массив или `@файл.json`; `--raw` отключает модификаторы.

| Запрос `kind` | Что измеряется |
|---|---|
| `distance` | Расстояние между точками (`[x,y,z]`, деталь, `vertex`, `face`, `mount`), м |
| `angle` | Угол при второй из трёх точек, градусы |
| `radius` | Радиус окружности через три точки, м |
| `area` | Суммарная площадь выбранных `faces` (или всей детали), м² |
| `volume` | Модуль ориентированного объёма замкнутой сетки, м³ |
| `thickness` | Минимальная толщина по лучу внутрь из выбранных треугольников, м |
| `gap` | Минимальное расстояние между поверхностями двух деталей, м (пересечение → 0) |
| `symmetry` | Макс. расстояние от отражённых вершин до поверхности (`axis`, `offset`), м |
| `proportion` | Отношение габаритов по двум осям сборки |
| `triangles` | Оценка треугольников одной детали (для всей сборки — `max_tris` в `check`) |
| `coaxial` | Наибольшее расстояние от концов отрезка длиной `span_m` первой оси до второй прямой (ловит и сдвиг, и наклон; для винта — кольца `tip`/`shoulder`, свои `rings` или `axis`/`origin`, для инструмента `boolean_stack` — `cutter`, для крепления сборки — `mount`) |

`conditions` передаются в `check` без `--part`: имя, `measure` и границы `min`/`max` (включительно). Ошибка измерения даёт `invalid_condition`, выход за допуск — `data.passed:false` и ошибку (например `condition_coaxial`). Всегда проверяй `data.passed` отдельно от `ok`.

## 4. Предпросмотр и сравнение (`M-80`, `M-81`)

```powershell
$step = '{"op":"move","part":"Fastener","verts":{},"offset":[0.02,0,0]}'
$views = '{"mode":"color","views":["front","persp"],"wireframe":false,"tile_size":384}'
& $z -p $project model preview $model $step "$project/preview.png" --opts $views --check-opts $checks --json
& $z -p $project model diff $model $other --out "$project/diff.png" --scale-m 0.02 --opts $views --json
```

- `preview` выполняет шаг или массив шагов в памяти (слева исходник, справа результат; до 8 видов на версию), возвращает `steps`, `diff`, `check`. Файлы моделей не меняются.
- `diff` сопоставляет видимые детали по имени: при той же топологии — смещения вершин, при разной — расстояния до другой поверхности (синий = 0, красный = `--scale-m` или отсутствие пары). `changed_textures` сравнивает встроенные PNG по слотам.

## 5. Ветвящаяся история и варианты (`M-82`, `M-108`)

```powershell
& $z -p $project model history $model checkpoint --name aligned --json
& $z -p $project model op $model $step --json
& $z -p $project model history $model undo --json
& $z -p $project model history $model redo --json
& $z -p $project model history $model switch --name aligned --json
& $z -p $project model history $model list --json
```

- `build --history` пишет `start` и каждый шаг рецепта. На готовом файле запись включает первый `checkpoint`.
- Одна команда `batch` — одна ревизия. Для `paint`, `project_paint`, `pbr_paint` параметры хранятся отдельно от снимка карт (`model history $model show --id 2`).
- Правка после отмены создаёт ветку без потери старой; в `list` видны `head`, именованные точки и родители; `redo --id` выбирает ветку, `switch --dry-run` проверяет восстановление без записи. Один распакованный снимок ограничен 512 МиБ.

## 6. Устойчивые ссылки (`M-87`)

Чтобы пережить перенумерацию после сохранения или разреза, бери объект `reference` из `model inspect` и передавай его целиком в селектор:

```powershell
$info = & $z -p $project model inspect $model --part Plate --opts '{"faces":{"ids":[0]}}' --json | ConvertFrom-Json
$face = $info.data.faces[0].reference
$request = @{faces = @{reference = $face}} | ConvertTo-Json -Compress -Depth 10
& $z -p $project model inspect $model --part Plate --opts $request --json
```

Ссылка хранит тип элемента, локальную точку, направление/нормаль, `tolerance` (по умолчанию 0.01 мм) и при наличии уникальный тег. При исчезновении или неоднозначности возвращается `SELECTION_MISMATCH`.

## 7. Происхождение дефектов и ремонт (`M-83`, `M-86`)

```powershell
& $z -p $project model explain $model --opts '{"part":"Plate","face":0}' --json
& $z -p $project model explain $model --opts '{"issue":"intersect"}' --json
```

- `explain` воспроизводит встроенный рецепт в памяти (показывает `changes` с индексами с нуля; если `matches_recipe:false`, были ручные правки).
- `model repair --opts` по умолчанию работает без сохранения (`--apply` записывает; `--out` делает сравнительный PNG; в рецепте — `"op":"repair"`):

| `--opts` | Действие |
|---|---|
| `{"part":"Body","fix":"winding","faces":{"ids":[6]}}` | Исправить обход выбранных граней по смежности и ориентации оболочки |
| `{"part":"Body","fix":"hole","near":[0,0.5,0],"radius":0.8}` | Закрыть один плоский контур внутри сферы (необязательный `material`; тег `repair_cap`, создаёт новую плоскую UV-проекцию) |
| `{"part":"Body","fix":"slivers","faces":{"tag":"cut"}}` | Повернуть общую диагональ узкого треугольника и соседа при совпадении материалов, UV и тегов |

## 8. Запуск тестов и фильтры

Из `rust/`: `cargo test -p zengine-model --features gpu-profile --test it` (переменная `ZENGINE_MODEL_PREVIEWS` сохраняет диагностические PNG/GLB/профили в указанную папку). Скрипт `scripts\check.cmd -Vulkan -SkipTests` из корня дополнительно проверяет рендер, материалы, переключение LOD и динамику с валидацией Vulkan.

| Фильтр | Что проверяется |
|---|---|
| `guides::` | Все `json`-блоки в `references/shape.md`, `references/character.md`, `references/assemblies.md` соответствуют `RecipeStep`, `SheetOpts`, `CheckOpts` |
| `contours:: studio::` | Отмена/повтор, одновременные проекции, регистрация, покраска видимого, ошибка ориентиров |
| `anatomy:: detail:: surface::` | Заготовки анатомии, конечности, локальный `multires` по `region`, независимость слоёв |
| `collision:: dynamics::` | Пересечения в `Walk`, швы, маски, 240 кадров динамики, крепления и затухание |
| `garment:: locks::` | Выкройки, припуски, вышивка, кружево на двух LOD, плетение, расчёсывание, локоны и шерсть |
| `paint_tools:: transfer::` | `pbr_paint`, изоляция оболочек, цветовые пространства, перенос карт, атлас |
| `brush::` | Независимость строчки от перестановки UV, переносимость `.zbrush.json` |
| `retopo:: motion::` | `feature_loops`, `stitch`, перенос морфов, IK/FK, скручивание, корректоры объёма и зазора |
| `styles:: families:: import::` | 5 стилей материалов, блик по волокнам, `pose_lods`, GPU-захват и повторный импорт GLB |
| `hardware:: assembly::` | Эскизы, пересчёт отверстий, крепёж, параметры, крепления, сопряжения, декали и износ |
| `curves:: quad_remesh::` | Кривые Безье, `offset`, `curve_to_mesh`, 4-RoSy квад-ретопология |
| `material_stack::` | Стек слоёв материала, скол эмали по каналам, фильтры, группы, история |
| `procedural:: materials_p2:: game_ready::` | `M-54–M-61`, `M-63–M-69`, `M-107`, `M-84`, `M-89–M-96`, `M-111` |
| `reference_fit:: inspection:: history:: schema::` | Калибровка/подгонка/симметризация, `inspect`/`measure`/`diff`/`repair`/`explain`, история, JSON Schema |

GUI-утилиты `tools/modeling/contours.py` и `patterns.py` проверяются из корня командой `python -B tools/modeling/test_ui.py -v` (Python 3.11+ с Tk, нужен графический сеанс).

## 9. Границы области подсистемы

`zengine-model` покрывает весь headless-конвейер (блоки `P1` и `P2` выполнены: `M-1–M-69`, `M-78–M-111` в пределах области). Вне плана: встроенный графический 3D/texture-редактор внутри `zengine-editor`, параметрическая анатомия уровня MetaHuman (`M-70–M-77`), CAD-кинематика (`M-36`), NURBS-поверхности с контролем кривизны (`M-49`) и мульти-видовая фотограмметрия / реконструкция по глубине (`M-38`, `M-39`; от фотоосновы реализована только генерация карты нормалей 1:1 `M-68`).
