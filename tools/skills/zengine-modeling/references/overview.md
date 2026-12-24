# Подсистема моделирования ZEngine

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
