# Обзор `zmodel` и команды CLI

## Архитектура и связь с ZEngine

- **Самостоятельный инструмент на Blood:** `tools/zmodel/` — отдельный пакет Blood (`package.blood`, зависимости `math`, `image`, `color`, `noise`), не зависящий от `rust/` и `managed/` движка ZEngine.
- **Формат `.zmodel`:** JSON-документ с частями модели (`parts`), неразрушающим стеком модификаторов (`modifiers`), скелетом (`skeleton`), клипами анимации (`clips`), кривыми (`curves`), сокетами (`sockets`), параметрами (`parameters`), ветвящейся историей ревизий (`history`), материалами (`materials`), встроенными PNG-текстурами (base64) и исходным рецептом (`recipe_json`).
- **Обмен с ZEngine через `.glb`:** `zmodel export` пишет стандартный бинарный glTF 2.0 (`.glb`) с зеркалированием оси X (`[-x, y, z]`) и перестановкой обхода треугольников (`(a, c, b)`), что точно совпадает с импортом `zengine-anim` в ZEngine. Встроенные PBR-текстуры (albedo, normal, metallic-roughness ORM, occlusion, emissive), скининг (`skins`, `JOINTS_0`, `WEIGHTS_0`) и анимации (`animations`) упакованы в BIN-чанк.
- **Полнота переноса:** реализованы все **Фазы 1, 2 и 3** ([tools/zmodel/ROADMAP.md](../../../../tools/zmodel/ROADMAP.md)).

## Возможности (Фазы 1–3)

| Область | Инструменты |
|---|---|
| Заготовки (`new_part`) | `cube`, `quadsphere`, `uv_sphere`, `cylinder`, `cone`, `torus`, `plane` |
| Селекторы | `all`, `tag`, `material`, `facing` (`+X`/`-X`/`+Y`/`-Y`/`+Z`/`-Z`/`front`/`back`/`top`/`bottom`/`left`/`right` + `max_deg`), `box_min`/`box_max`, `indices` |
| Полигональные и топологические операции | `transform`, `tag_faces`, `extrude`, `inset`, `bevel`, `subdivide`, `mirror`, `solidify`, `smooth`, `merge_by_distance`, `flip_normals`, `slice`, `halve`, `bridge_faces`, `cap_hole`, `grid_fill`, `triangulate`, `quadrangulate`, `spin`, `symmetrize`, `repair` |
| Модификаторы, булевы, скульптинг и ремеш | `boolean` (`union`/`difference`/`intersection`), `add_modifier`/`apply_modifiers`, `array`, `weighted_normals`, `displace`, `shrinkwrap`, `sculpt` (9 кистей + X-симметрия), `volume` (SDF Surface Nets), `voxel_remesh`, `quad_remesh`, `decimate` (QEM), `generate_lods`, `transfer` |
| Генераторы форм, мира и персонажей | `curve`, `curve_to_mesh`, `lathe`, `loft`, `sweep`, `patch`, `warp`, `lattice`, `sketch`, `hardware`, `architecture`, `trim_strip`, `foliage`, `scatter`, `panelize`, `route_cable`, `damage`, `field`, `geo_graph`, `anatomy`, `garment`, `drape`, `groom`, `path_array` |
| Риггинг и анимация | `rig_from_template` (`humanoid`/`quadruped`/`chain`), `bone_chain`, `auto_skin`, `smooth_weights`, `motion_clip`, `pose`, `two_bone_ik` |
| Сборка и продакшен | `parameters`, `socket`, `mate`, `set_pivot`, `collider` (`box`/`sphere`/`capsule`/`convex_hull`), `impostor`, `optimize`/`pack_asset` |
| UV, текстуры, кисти и референсы | `auto_seams`, `uv_unwrap`, `uv_op`, `proc_tex`, `photo_normal`, `project_tex`, `paint`, `project_paint`, `material_stack`, `smart_material` (`edge_wear`/`dirt`/`dust`/`proximity`), `bake`, 12 кистей (`brush list`/`preview`), `calibrate`, `fit_reference`, `contour_drag` |
| Контроль, история и предпросмотр | `validate-recipe`, `schema`, `describe`, `check`, `measure` (11 метрик), `diff`, `inspect`, `history` (`checkpoint`/`branch`/`undo`/`redo`/`switch`), CPU контакт-лист `sheet`, экспорт и импорт `.glb` |

## Основные команды CLI

```powershell
# Создание, сборка рецепта и одиночная операция
zmodel new Temp/box.zmodel --primitive cube --name Box --json
zmodel validate-recipe recipe.json
zmodel build recipe.json Temp/model.zmodel --export-glb Assets/Models/Model.glb --sheet Temp/model.png --check
zmodel op Temp/model.zmodel @step.json --json

# Булевы, модификаторы, скульптинг, ремеш, LOD и риггинг
zmodel boolean Temp/model.zmodel --a Body --b Cutter --mode difference
zmodel modifier Temp/model.zmodel --part Body --kind subdivision --levels 1
zmodel modifier Temp/model.zmodel --part Body --apply
zmodel sculpt Temp/model.zmodel --brush inflate --point 0.3,0.3,0 --radius 0.4 --strength 0.08 --symmetry-x
zmodel remesh Temp/model.zmodel --mode voxel --voxel-size 0.08
zmodel lod Temp/model.zmodel --ratios 0.5,0.25
zmodel rig Temp/model.zmodel --template humanoid --height 1.75 --auto-skin

# UV, запекание, кисти, упаковка и калибровка по референсам
zmodel uv Temp/model.zmodel --method lscm --margin 4 --size 512
zmodel bake Temp/model.zmodel --low Body --high Body --maps normal,ao,curvature --size 256
zmodel brush list
zmodel brush preview dry_bristle Temp/dry_bristle.png --size 64
zmodel pack Temp/model.zmodel --max-tris 4000 --size 512
zmodel calibrate Temp/corrs.json --width 512 --height 512

# Контроль качества, измерения, ремонт, история и контакт-лист
zmodel describe Temp/model.zmodel
zmodel check Temp/model.zmodel --max-tris 5000
zmodel measure Temp/model.zmodel --metric volume
zmodel diff Temp/v1.zmodel Temp/v2.zmodel
zmodel repair Temp/model.zmodel --mode all
zmodel inspect Temp/model.zmodel --kind face --index 0
zmodel history Temp/model.zmodel checkpoint --label base
zmodel sheet Temp/model.zmodel Temp/color.png --mode color --tile-size 256 --no-wireframe --json

# Экспорт/импорт GLB и полная схема операций
zmodel export Temp/model.zmodel Assets/Models/Model.glb --json
zmodel import Assets/Models/Source.glb Temp/editable.zmodel --json
zmodel schema
```
