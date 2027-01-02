---
name: zengine-modeling
description: "Создавай и дорабатывай 3D-модели и PBR-текстуры для ZEngine через самостоятельный Blood CLI zmodel (tools/zmodel/), JSON-рецепты, .zmodel и экспорт в GLB."
---

# Моделирование и текстурирование для ZEngine (`zmodel`)

Подсистема моделирования и текстурирования вынесена из движка ZEngine в самостоятельный headless-инструмент **`zmodel`** на языке Blood ([tools/zmodel/](../../../tools/zmodel/README.md)). Команд `zengine model ...`, формата `.zmodel` внутри движка и C# API `ZEngine.Modeling` больше нет: модели создаются и редактируются в `zmodel`, а в проект ZEngine передаются готовые бинарные **`.glb`** (glTF 2.0 Binary) с встроенными PBR-картами.

Сохраняй редактируемый исходник `.zmodel` и декларативный JSON-рецепт отдельно от экспортируемого `.glb` (например, в рабочей папке вне `Assets/` или рядом в `Source/`), а в `Assets/Models/` клади готовый `.glb`. При анализе существующей модели начинай с осмотра без пересборки. При создании задавай реальные размеры в метрах и проверяй силуэт с нескольких сторон до детализации.

## Выбери справочник по текущей задаче

| Задача | Что открыть |
|---|---|
| Архитектура `zmodel`, команды CLI и обмен с ZEngine через GLB | [Обзор и команды CLI](references/overview.md) |
| Построить форму: примитивы, селекторы, полигональные операции и UV | [Форма и UV](references/shape.md) |
| Настроить процедурные текстуры, нормали по фото, проекции, покраску, запекание и стек слоёв | [Текстурирование и PBR](references/texturing.md) |
| Найти JSON-пример конкретной операции рецепта | [Операции рецепта](references/operations.md) и `zmodel schema` |
| Проверить геометрию, УФ-развёртку и рендер контакт-листов | [Проверка и осмотр](references/review.md) |
| Статус расширенных модулей (Фазы 2–3 переноса на Blood) | [tools/zmodel/ROADMAP.md](../../../tools/zmodel/ROADMAP.md) |

## Подготовка

- Собери или найди бинарник `zmodel.exe` из каталога `tools/zmodel/` репозитория ZEngine:

```powershell
Push-Location tools/zmodel
New-Item -ItemType Directory -Force Temp | Out-Null
blood build -o Temp\zmodel.exe
Pop-Location
```

- Можно также запускать напрямую через `blood run -- <аргументы>` из `tools/zmodel/`. Проверь `zmodel.exe --help` и `zmodel.exe schema`.
- Пиши JSON-рецепты в UTF-8 (поддерживается и UTF-8 с BOM из Windows PowerShell). Для `op` передавай шаг как `@file.json`, чтобы PowerShell не удалял кавычки внутри JSON.
- `build` перезаписывает выходной `.zmodel`, `op`, `uv` и `bake` изменяют `.zmodel` на месте. Для итераций сохраняй промежуточные версии рецепта и проверяй чистую пересборку.
- Единицы и оси: левосторонняя система координат, Y вверх, метры, углы в градусах (совпадает с ZEngine; при `export` / `import` `.glb` выполняется зеркалирование X и перестановка обхода треугольников). Камера `front` смотрит от `−Z`, `side` от `+X`. Селектор `facing: "front"` означает `+Z`, поэтому для видимой спереди грани используй `"-Z"`.

## Сборка, просмотр и экспорт в ZEngine

Пример первого прогона на [примере рецепта](assets/vase.json). В примерах `$zmodel`, `$skill` и `$work` — пути к `zmodel.exe`, каталогу этого `SKILL.md` и рабочей папке.

```powershell
$recipe = "$skill/assets/vase.json"
$model = "$work/Vase.zmodel"
$glb = "$project/Assets/Models/Vase.glb"
$out = "$work/Temp/Vase-v01"

$validation = & $zmodel validate-recipe $recipe | ConvertFrom-Json
if ($LASTEXITCODE -or !$validation.passed) { $validation; throw 'Invalid recipe' }

& $zmodel build $recipe $model --export-glb $glb --check
if ($LASTEXITCODE) { throw 'zmodel build failed' }

python "$skill/scripts/review.py" $model $out --cli $zmodel --tile-size 256
```

- [review.py](scripts/review.py) (Python 3.9+, без внешних библиотек) сохраняет `describe.json`, `check.json` и два контакт-листа `clay.png` и `color.png`. При `passed: false` скрипт возвращает код `2`, но сохраняет листы для диагностики.
- Без Python используй напрямую `zmodel describe`, `zmodel check` и `zmodel sheet` с `--mode clay` и `--mode color` (`--no-wireframe` для чистого просмотра текстур, `--mode normals` / `uv_checker` / `wireframe` / `roughness` / `height` для диагностики).
- Обратный импорт из GLB выполняется командой `zmodel import Source.glb Editable.zmodel --json`. При импорте восстанавливаются сетки, UV0, материалы и встроенные PNG-текстуры, но не восстанавливается исходный JSON-рецепт — храни `.zmodel` и рецепт отдельно.
- После экспорта `.glb` в `Assets/Models/` движок ZEngine импортирует его стандартно через `AssetDatabase` (или `zengine -p $project asset list` / `scene instantiate`).

## Приёмка

1. Открой `clay.png` и `color.png`. Проверь силуэт, пропорции, отсутствие дыр, швов текстуры и растяжений UV (при сомнениях сделай `--mode uv_checker` и `--mode normals`).
2. Проверь поле `passed` в `check.json` и разбери `issues` (`non_manifold`, `open_boundary`, `degenerate_faces`, `over_budget`, `uv_out_of_bounds`, `uv_zero_area`). Проверь `summary.dimensions` и `estimated_tris` (при необходимости передай `--max-tris <лимит>`).
3. Убедись, что экспортированный `.glb` лежит в целевом каталоге проекта ZEngine и имеет ненулевой размер. Оставь исходный рецепт и `.zmodel` для дальнейших правок.
4. Верни пути к результатам (`.glb`, `.zmodel`, рецепт, проверенные PNG), укажи габариты, число треугольников и оставшиеся замечания.

## Покрытие и возможности

Реализованы все **три фазы** переноса на Blood ([ROADMAP.md](../../../tools/zmodel/ROADMAP.md)):
- **Фаза 1 (ядро):** `BMesh`, 7 примитивов, селекторы, полигональные операции (включая замкнутый `bevel`), `TriBvh`, UV (`box`/`planar`/`cylindrical`/`spherical`/`lscm`), процедурные текстуры, нормали 1:1 по фото, проекции, запекание карт, 2D/3D покраска, `MaterialStack`, `.zmodel`, GLB экспорт/импорт, CPU контакт-лист.
- **Фаза 2 (скульпт, модификаторы, ремеш, риг):** CSG `boolean`, неразрушающий стек модификаторов, 9 кистей скульптинга + SDF-объёмы (Surface Nets), воксельный/квад-ремеш, QEM-децимация и LOD, перенос атрибутов, генератор архитектуры и трим-листов, риггинг (`humanoid`/`quadruped`/`chain`), автоскининг, клипы анимации, 2-костная IK и экспорт `skins` + `animations` в `.glb`.
- **Фаза 3 (генераторы, сборки, контроль и референсы):** кривые/lathe/loft/sweep/patch/warp/lattice/sketch/hardware, foliage/scatter/panelize/route_cable/damage/field/geo_graph, anatomy/garment/drape/groom/path_array, сокеты/mate/pivot/коллайдеры/импосторы/pack, топологические операции (`slice`/`halve`/`bridge_faces`/`cap_hole`/`grid_fill`/`triangulate`/`quadrangulate`/`spin`/`symmetrize`), `repair`/`measure`/`diff`/`inspect`/ветвящаяся `history`, калибровка камер и подгонка по референсам, 12 процедурных кистей и смарт-материалы (`edge_wear`/`dirt`/`dust`/`proximity`).
