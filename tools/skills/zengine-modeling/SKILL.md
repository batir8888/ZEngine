---
name: zengine-modeling
description: Документация и руководство по 3D-моделированию в ZEngine (`zengine-model`): CLI `zengine model`, JSON-рецепты `.zmodel`, C# API `ZEngine.Modeling`, примитивы, скульптинг, кривые, ретопология, выкройки, волосы, риг, покраска, кисти, стек материалов, процедурная генерация, параметрические сборки, подгонка по референсам, проверка, история, упаковка, оптимизация и экспорт GLB.
---

# Моделирование в ZEngine (`zengine-model`)

Полная документация и рабочий регламент подсистемы процедурного и полигонального моделирования ZEngine (`rust/crates/zengine-model`). Позволяет AI-агентам, CLI-сценариям и C#-скриптам создавать highpoly- и оптимизированные lowpoly-модели, пропсы, hard-surface сборки, одежду и риггированных персонажей прямо внутри проекта.

> **Рекомендуемый путь использования** — либо через **CLI-команды** (`zengine model ...`), либо через **C# API** (`ZEngine.Modeling` внутри редакторских скриптов, `zengine scripts eval` и `[CliCommand]`). Оба пути автоматически валидируют операции и синхронизируют изменённые `.zmodel` со сценой редактора. RPC-методы `model.*` и внутренние мосты `editor.model.*` описаны как транспортный слой для `--live` и внешних интеграций.

Работай с редактируемым ассетом. Для новой модели сохраняй воспроизводимый JSON-рецепт, собирай `.zmodel` и открывай полученные PNG. Для правки готовой модели сначала сними исходные виды. При запросе только на анализ оставь исходник без изменений.

## Карта документации

| Файл | Что внутри |
|---|---|
| [Полный справочник операций (126 `RecipeStep`)](references/operations.md) | Проверенные тестом JSON-примеры всех операций, не вошедших в тематические разделы: Edit Mode, отверстия, теги/флаги рёбер, все модификаторы, `voxel_remesh`, `rig_from_template`/`auto_skin`, P2-генераторы, материалы и game-ready (плюс оговорка по `uv_op`) |
| [C# API (`ZEngine.Modeling`) и RPC (`model.*`)](references/api.md) | Полный справочник методов `ModelTools` и `ModelSession`, таблица всех 32 RPC-методов `model.*` и внутренних мостов `editor.model.*` |
| [Форма, топология и процедурная генерация](references/shape.md) | Примитивы, `sweep`, `volume`, семантический выбор, `multires` (включая локальный `region` и слои), `warp`, `relief`, кривые Безье (`M-53`), `quad_remesh` (`M-52`), `displace`, запекание и LOD, процедурное моделирование (`M-54–M-61`), упаковка/оптимизация игровых ассетов (`M-84`, `M-89–M-96`, `M-111`), примеры C# |
| [Референсы и локальная правка](references/reference.md) | Сравнение силуэтов и `compare.regions`, системы координат и `--pick`, экранная правка `screen_edit` с трафаретом, `contours.py` и `fit_landmarks`, калибровка камеры (`M-37`), подгонка по маскам и ориентирам (`M-40`, `M-41`, `M-43`), симметризация (`M-42`), `warp` |
| [Персонажи, костюмы и деформации](references/character.md) | Анатомия (`head`/`body`/`hand`/`creature`), `detail` и `curvature_mask`, выкройки/швы/отделка и `patterns.py`, `separate`/`drape`/`dynamics`, волосы/шерсть `groom`/`edit_groom`, ретопология `feature_loops`/`patch`/`stitch`, скелет/IK/FK/корректоры, аудит контактов в движении, `bake_material`, `character_atlas`, стили материалов и `fiber`, PBR-проверка в редакторе, `pose_lods` и профиль GPU |
| [Покраска, кисти и материалы](references/texturing.md) | `paint`, `project_paint`, `pbr_paint`, `distance:"surface"`, каналы и `displace`, расстановка отпечатков `stroke` (`M-97`), ресурсы `.zbrush.json` (`M-98`), импорт/захват/проба (`M-99`), динамика мазка (`M-100`), 12 встроенных кистей и C#-шаблон (`M-101`), стек слоёв `material_layer` (`M-62`), пути (`M-102`), материальные кисти (`M-103`), маски (`M-104`), ретушь (`M-105`), 3D/UV и радиальная симметрия (`M-106`), конструктор кистей (`M-107`), скорость (`M-108`), `proc_texture`/`smart_material`/`project_texture`/`trim_strip`/`uv_op`/`photo_to_normal`/`library` (`M-63–M-69`) |
| [Параметрические сборки и механика](references/assemblies.md) | `parameters`, `define` и формулы с единицами (`M-31`), граф пересчёта, `instance` и `detach` (`M-32`, `M-35`), крепления `mount` (`M-33`), сопряжения `mate`/`unmate` (`M-34`), эскизы `sketch`/`adjust_sketch`, `boolean_stack`/`edit_stack`, `profile_bevel`, `patch` (Безье/NURBS), `lathe`, `path_array`, крепёж `hardware`, `decal`, `pbr_paint.wear` |
| [Проверка, история и тесты](references/review.md) | JSON Schema и `validate-recipe` (`M-85`, `M-109`), `inspect` (`M-78`), `measure` и `conditions` (`M-79`, `M-88`), `preview` и `diff` (`M-80`, `M-81`), ветвящаяся история `history` (`M-82`, `M-108`), устойчивые ссылки (`M-87`), `explain` и `repair` (`M-83`, `M-86`), наборы тестов и границы области подсистемы |

В дереве движка эталонные рецепты и тестовые маски находятся в `docs/modeling/` (13 JSON-рецептов, `reference-fit.json` и `references/*.png`). Точный контракт всех **126** операций хранится в `RecipeStep` (`rust/crates/zengine-model/src/recipe.rs`) и выводится командой `zengine model schema`. В отдельной поставке общая подсказка по CLI доступна через `& $z skill show --format human`.

## Архитектура и формат `.zmodel`

- **Полигональное ядро (`BMesh`):** radial-edge граф с квадами, треугольниками и n-гонами, угловыми UV0/UV1, флагами рёбер (`crease`, `sharp`, `seam`), слотами материалов, именованными тегами, весами скиннинга и морф-таргетами (blend shapes), которые автоматически интерполируются при топологических операциях.
- **Формат `.zmodel`:** регистрируется как `AssetType::Model`. Хранит части модели, стеки модификаторов, материалы (включая стек слоёв `layers`), встроенные текстуры, кривые Безье, скелет, клипы, настройки динамики, параметрические детали, историю и опциональный декларативный JSON-рецепт. Тяжёлые сетки (>8192 вершин) автоматически сжимаются `deflate`.
- **Чистый плеер и веб-сборки:** `zengine-player` (Desktop и Web/Wasm) не линкует `zengine-model`. При сборке игры (`build_pipeline`) каждый `.zmodel` компилируется в компактный бинарный `.glb` (кэшируется в `Library/BuildModels/`) и пакуется в `game.pak` под тем же путём/GUID.
- **Живой редактор и синхронизация сцены (`M-110`):** все команды `zengine model ...` и C# API `ZEngine.Modeling` при открытом редакторе обновляют ассет через `AssetDatabase::invalidate_asset` и автоматически синхронизируют экземпляры `.zmodel` на сцене (`sync_model_instances`, `check_for_model_changes`) с сохранением `Transform` и пользовательских дочерних объектов. Инспектор `.zmodel` показывает сводку частей, материалов, слоёв, скелета и рецепта и содержит кнопки **Reload & Sync Scene** и **Export GLB**.

## Возможности ядра

| Область | Инструменты |
|---|---|
| Заготовки | `cube`, `quadsphere` (100% квады), `uv_sphere`, `cylinder`, `cone`, `plane`, `torus`, `circle`, `profile`, `sweep`, `volume` (`ellipsoid`, `box`, `limb`) |
| Семантический выбор | `facing` (с допуском), `outer` (отсев внутренних стенок полостей), `x`/`y`/`z`, `near`+`radius`, `extreme`, `boundary`, `sharp_deg`, `seam`, `tag`, `grow`/`shrink`, `edge_loop`, `edge_ring`, `boundary_loops`, строгая проверка `expect`, устойчивые `reference` |
| Edit Mode | `extrude`, `extrude_along`, `extrude_edges`, `inset`, `bevel`, `profile_bevel`, `loop_cut`, `slice`, `knife`, `grid`, `slide`, `connect`, `subdivide`, `bridge`, `bridge_faces`, `cap` (`strip`/`ngon`/`fan`), `spin`, `lathe`, `move`/`scale`/`rotate`/`align`, `lattice`, `mesh_deform`, `loft`, `circle`, `dissolve`, `merge_by_distance`, `collapse`, `halve`, `recalc_normals`, `triangulate`, `quadrangulate` |
| Модификаторы | `Multires` (включая `region` и слои), `Mirror`, Catmull-Clark `Subdivision` (с `crease`), `Solidify`, `Bevel`, `Array`, `Decimate` (QEM), `WeightedNormals` |
| Скульпт и ретопология | `grab`, `inflate`, `smooth`, `flatten`, `scrape`, `crease`, `pinch`, `clay`, `relief`, `warp`, `detail`, `shape` (`elastic`, `snake_hook`, `smear`, `boundary`, `pose`, `slide_relax`, `draw_sharp`, `clay_strips`, `layer`), `stroke`, `curvature_mask`, `shrinkwrap`, `patch`, `feature_loops`, `stitch`, `quad_remesh`, `curve`/`curve_edit`/`curve_to_mesh` |
| Объём и CSG | Voxel Remesh (SDF + Surface Nets → 100%-квад manifold-база, `smooth_union_k`), CSG Boolean (`union`, `difference`, `intersection`), `boolean_stack`/`edit_stack` |
| Game-Ready | UV-швы, проекции (`box`, `planar`, `cylindrical`, `spherical`), **LSCM**, `uv_op`, упаковщик атласов, `character_atlas`, `pose_lods`, запекание highpoly → lowpoly (`albedo`, `roughness`, `metallic`, `emissive`, `normal`, `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id`), `bake_material`, `pack_asset`, `optimize`, коллайдеры, сокеты, pivot, префабы, импосторы |
| Персонажи и риг | Шаблоны анатомии (`head`, `body`, `hand`, `creature`), шаблоны скелета (`humanoid`, `quadruped`, `chain`), `landmark_rig`, `bone_chain`, `twist_weights`, `smooth_weights`, `transfer_skin`, `rig_controls` (лимиты, IK/FK, выражения, виземы), `corrective`, `pose_corrective`, `motion_clip`, импорт `.glb`/`.fbx` |
| Одежда и волосы | `pattern`, `alter_pattern`, `trim` (`embroidery`, `ruffle`, `lace`, `cord`, `braid`), `separate`, `drape`, `dynamics` (`Cloth`), `groom`, `edit_groom`, `fur`, стили (`toon`/`skin`/`eye`/`hair`/`fabric`), `fiber` |
| Процедурное моделирование | `field`, `geo_graph`, `scatter`, `panelize`, `architecture` (`door`/`window`, крыши `flat`/`gable`/`hip`/`shed`, лестницы), `foliage` (`deciduous`/`spruce`/`pine`, 4 сезона), `route_cable`, `damage` |
| Промышленные детали и сборки | `sketch`/`adjust_sketch`, `parameters`, `define`, `instance`, `detach`, `mount`, `mate`/`unmate`, `hardware` (10 видов, 4 шлица), `path_array`, `decal`, `pbr_paint.wear` |
| Контроль и визуализация | `schema`, `validate-recipe`, `inspect`, `measure`, `check`, `explain`, `repair`, `diff`, `preview`, `history`, `calibrate`, `fit`, `symmetrize`; CPU-листы (`clay`, `color`, `wireframe`, `normals`, `normal_map`, `roughness`, `height`, `uv_checker`, `weights`, `highlight`, `focus`, `--ref`, `--pick`) и GPU PBR (`model pbr-sheet` / `--mode pbr`) |

## Подготовка

- Найди CLI в указанной пользователем поставке, в `PATH` или в дереве движка (`dist/zengine.exe`, `rust/target/release/zengine.exe`, `rust/target/debug/zengine.exe`). Проверь `model --help`. Для живого редактора используй CLI той же версии. `zengine-editor.exe --help` запустит GUI.
- Отделяй каталог движка от проекта с `Assets` и `ProjectSettings`. Проверь `& $z -p $project project info --json`. Если нужен самостоятельный ассет и проекта нет, создай пустой проект в свободной рабочей папке командой `& $z project new $project --empty --json`. Не размещай модели пользователя в каталоге поставки по умолчанию.
- В примерах PowerShell `$z`, `$project` и `$skill` — абсолютные пути к CLI, проекту и каталогу этого `SKILL.md`. Для внешних JSON и PNG используй абсолютные пути. `Assets/...` отсчитывается от проекта. Пиши JSON в UTF-8 без BOM. `build` принимает путь, `op` и `--opts` принимают `"@$file"`.
- `build` может перезаписать результат (включая историю), `op` и `batch` меняют модель на месте. Для итераций используй свободные имена или копию без дублирования `.meta`. Удачные правки переноси в рецепт и проверяй чистую пересборку.
- Единицы и оси: левосторонняя система, Y вверх, метры (в окне выкроек `patterns.py` — миллиметры), время в секундах, углы в градусах. Индексы материалов, вершин, граней, сторон выкроек и проекций в JSON начинаются с нуля. Камера `front` смотрит от `−Z`, `side` от `+X`. Селектор `facing:"front"` означает `+Z`, поэтому для видимой спереди плоскости используй `"-Z"`.

## Основные команды CLI

```sh
# 1. Сборка по декларативному рецепту с историей, проверкой и листом видов
zengine model build Assets/Recipes/mug.json Assets/Models/Mug.zmodel --history --check --sheet Temp/mug_v1.png --json

# 2. Пошаговая правка и визуальная проверка с референсом
zengine model op Assets/Models/Mug.zmodel '{"op":"bevel","edges":{"sharp_deg":70},"width":0.003,"segments":2}' --json
zengine model sheet Assets/Models/Mug.zmodel Temp/mug_v2.png --ref ref_front.png --highlight handle --json
zengine model check Assets/Models/Mug.zmodel --json

# 3. UV, запекание highpoly -> lowpoly, LOD и экспорт в GLB
zengine model uv Assets/Models/Prop.zmodel unwrap --part Low --method lscm --json
zengine model bake Assets/Models/Prop.zmodel --low Low --high High --map normal --map ambient_occlusion --out-dir Assets/Textures --embed --json
zengine model lod Assets/Models/Prop.zmodel --part Low --ratio 0.5 --ratio 0.25 --json
zengine model export Assets/Models/Prop.zmodel Assets/Models/Prop.glb --json

# 4. Проверка в реальном PBR-рендерере редактора
zengine model pbr-sheet Assets/Models/Prop.zmodel Temp/prop_pbr.png --json

# 5. Упаковка под бюджет draw calls/атласов и оптимизация под полигоны/текстуры
zengine model pack Assets/Models/Prop.zmodel Assets/Models/PropPacked.glb --opts '{"max_draw_calls":2,"atlas_size":1024}' --json
zengine model optimize Assets/Models/Prop.zmodel Assets/Models/PropOpt.glb --opts '{"max_tris":5000,"max_texture_size":1024}' --json
```

Полный список подкоманд `zengine model`: `new`, `from-asset`, `build`, `brush`, `history`, `op`, `batch`, `modifier`, `sculpt`, `remesh`, `boolean`, `uv`, `bake`, `lod`, `rig`, `describe`, `calibrate`, `fit`, `inspect`, `measure`, `schema`, `validate-recipe`, `explain`, `repair`, `diff`, `preview`, `check`, `sheet`, `pbr-sheet`, `export`, `pack`, `optimize`.

## Сборка и просмотр

Пример первого прогона на [полой вазе](assets/vase.json). Для своей задачи задай собственные рецепт, путь модели и новый каталог проверки.

```powershell
$recipe = "$skill/assets/vase.json"
$model = 'Assets/Tide.zmodel'
$out = "$project/Temp/Tide-v01"
& $z -p $project model build $recipe $model --check --json
if ($LASTEXITCODE) { throw 'model build failed' }
python "$skill/scripts/review.py" $project $model $out --cli $z --tile-size 512
```

Для имеющейся модели начни со строки `python`. [review.py](scripts/review.py) на Python 3.9+ без внешних библиотек сохраняет `describe.json`, `check.json` и два листа с JSON-отчётами. Для поз, камер и ограничений передай файлы `--sheet-opts` и `--check-opts` обычными путями. Код 2 при `data.passed:false` оставляет листы для диагностики. При ошибке запуска изучи stderr и отчёт команды. Для новой итерации выбери новый `$out`.

Без Python выполни `model describe`, `model check` и `model sheet` с `--mode clay` и `--mode color`, каждый раз передавая `--no-wireframe` для листа. Для импорта сначала используй `& $z -p $project model from-asset Assets/Source.glb $model --json` с новым именем назначения (поддерживаются glTF, GLB и FBX). При обратном импорте GLB восстанавливаются сетки, UV0/UV1, веса, кадры суставов/морфов, встроенные карты и свойства ZEngine, но теряются история мазков, теги, исходные выкройки, модификаторы и нетронутые кривые анимации — оригинал `.zmodel` сохраняй отдельно.

## Приёмка

1. Открой `clay.png` и `color.png`. На уменьшении проверь узнаваемость и силуэт, в полном размере осмотри стыки, толщину кромок, оттенки и швы. Для невидимых мест добавь `--view back --view bottom`, для сетки `--mode wireframe`. Сравни с исходником в тех же камерах. Исправь видимые дефекты и повтори затронутые проверки.
2. Проверь `data.check.passed` у `build --check` или `data.passed` у `check` отдельно от `ok`. Разбери `data.issues`, включая `warn`. Смотри координаты `locations` через `--focus=x0,y0,z0,x1,y1,z1` в мировых единицах. Проверь `summary.dimensions` и `estimated_tris`. Поле `tris` считает только исходные треугольные грани. Для бюджета задай `{"max_tris":5000}` со своим пределом. Выше 200 000 граней общая статическая проверка контактов пропускается.
3. Для финальной проверки PBR в запущенном редакторе проекта вызови `& $z -p $project model pbr-sheet $model "$out/pbr.png" --json`. CPU-режим `color` показывает упрощённый свет. При запросе GLB выполни `& $z -p $project model export $model "$project/Tide.glb" --json`. Оставь исходники для правок.
4. Верни пути к результатам, покажи проверенное изображение, укажи размеры, бюджет и оставшиеся замечания. Отдельно отметь, если для задачи требовалась проверка в редакторе или в движении и её не удалось выполнить.
