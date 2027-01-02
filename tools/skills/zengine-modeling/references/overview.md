# Обзор `zmodel` и команды CLI

## Архитектура и связь с ZEngine

- **Самостоятельный инструмент на Blood:** `tools/zmodel/` — отдельный пакет Blood (`package.blood`, зависимости `math`, `image`, `color`, `noise`), не зависящий от `rust/` и `managed/` движка ZEngine.
- **Формат `.zmodel`:** JSON-документ с частями модели (`parts`), материалами (`materials`), встроенными PNG-текстурами (base64) и исходным рецептом (`recipe_json`). Хранится отдельно как редактируемый исходник.
- **Обмен с ZEngine через `.glb`:** `zmodel export` пишет стандартный бинарный glTF 2.0 (`.glb`) с зеркалированием оси X (`[-x, y, z]`) и перестановкой обхода треугольников (`(a, c, b)`), что точно совпадает с импортом `zengine-anim` в ZEngine. Встроенные PBR-текстуры (albedo, normal, metallic-roughness ORM, occlusion, emissive) упакованы в BIN-чанк.
- **Дальнейший перенос:** текущая реализация покрывает **Фазу 1**. Расширенные модули (CSG-булевы, модификаторы, скульптинг, ремеш, LOD, риггинг, одежда, параметрические сборки) описаны в [tools/zmodel/ROADMAP.md](../../../../tools/zmodel/ROADMAP.md).

## Возможности Фазы 1

| Область | Инструменты |
|---|---|
| Заготовки (`new_part`) | `cube`, `quadsphere`, `uv_sphere`, `cylinder`, `cone`, `torus`, `plane` |
| Селекторы | `all`, `tag`, `material`, `facing` (`+X`/`-X`/`+Y`/`-Y`/`+Z`/`-Z`/`front`/`back`/`top`/`bottom`/`left`/`right` + `max_deg`), `box_min`/`box_max`, `indices` |
| Полигональные операции | `transform`, `tag_faces`, `extrude`, `inset`, `bevel`, `subdivide` (Catmull-Clark), `mirror`, `solidify`, `smooth`, `merge_by_distance`, `flip_normals`, `assign_material`, `set_material` |
| UV и `TriBvh` | `auto_seams`, `uv_unwrap` (`box`, `planar_x`, `planar_y`, `planar_z`, `cylindrical_y`, `spherical`, `lscm`), упаковка островов с полями, ускоренный `TriBvh` для лучей и ближайших точек |
| Текстурирование и PBR | `proc_tex` (`gradient`, `cellular`, `fbm_noise`, `wood`, `fabric`, `brick`, `stone`), `photo_normal` (Шарр 3×3 1:1), `project_tex` (`triplanar`, `box`, `planar_x/y/z`, `cylindrical_y`), `paint` (2D UV и 3D), `material_stack` (`fill`, `procedural`, `paint`, `filter` + маски `uniform`/`noise`/`height_range`/`slope`), `bake` (`normal`, `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id`) |
| Контроль и предпросмотр | `validate-recipe`, `schema`, `describe`, `check`, CPU контакт-лист `sheet` (`clay`, `color`, `wireframe`, `normals`, `uv_checker`, `roughness`, `height`), экспорт и импорт `.glb` |

## Основные команды CLI

```powershell
# Создание нового .zmodel из базового примитива
zmodel new Temp/box.zmodel --primitive cube --name Box --json

# Валидация рецепта и сборка модели с экспортом GLB, листом видов и проверкой
zmodel validate-recipe recipe.json
zmodel build recipe.json Temp/model.zmodel --export-glb Assets/Models/Model.glb --sheet Temp/model.png --check

# Применение одного шага рецепта к существующему .zmodel
zmodel op Temp/model.zmodel @step.json --json

# UV-развёртка и запекание карт
zmodel uv Temp/model.zmodel --method lscm --margin 4 --size 512
zmodel bake Temp/model.zmodel --low Body --high Body --maps normal,ao,curvature --size 256

# Сводка, проверка топологии и рендер контакт-листа
zmodel describe Temp/model.zmodel
zmodel check Temp/model.zmodel --max-tris 5000
zmodel sheet Temp/model.zmodel Temp/color.png --mode color --tile-size 256 --no-wireframe --json

# Экспорт в GLB и обратный импорт
zmodel export Temp/model.zmodel Assets/Models/Model.glb --json
zmodel import Assets/Models/Source.glb Temp/editable.zmodel --json

# Краткая схема поддерживаемых операций
zmodel schema
```
