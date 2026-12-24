# Полный справочник операций `RecipeStep` (126 операций)

Этот файл дополняет тематические руководства ([shape.md](shape.md), [reference.md](reference.md), [character.md](character.md), [texturing.md](texturing.md), [assemblies.md](assemblies.md), [review.md](review.md)) и содержит рабочие JSON-примеры для всех остальных операций `RecipeStep`, включая 17 базовых операций, ранее отсутствовавших в скилле, а также все P2-генераторы, материалы и game-ready инструменты.

Все блоки с примерами JSON в этом файле автоматически проверяются тестом `zengine-model::guides::` против `RecipeStep`.

> Рекомендуемый путь выполнения операций: через CLI (`zengine model build` / `op` / `batch`) или через C# API (`ModelSession.Step` / `ModelTools`). См. [api.md](api.md).

## 1. Edit Mode, топология и отверстия

`extrude`, `extrude_along`, `inset`, `loop_cut`, `slice`, `slide`, `bridge_faces`, `subdivide`, `halve`, `spin`, `align`, `rotate`, `scale`, `merge_by_distance`, `recalc_normals`, `delete_faces`, `dissolve_edges`, `cap_hole`, `circle_hole`, `grid_fill`, `knife_project`, `shrinkwrap`, `lattice`, `mesh_deform`, `loft`, `boolean`, `uv_unwrap`:

```json
[
  {"op":"extrude","part":"Body","faces":{"facing":"+Y"},"dist":0.25,"scale":0.9,"tag_top":"top","tag_sides":"sides"},
  {"op":"extrude_along","part":"Body","faces":{"tag":"top"},"points":[[0,0.3,0],[0,0.5,0.2]],"scale":[1.0,0.7],"smooth_substeps":2},
  {"op":"inset","part":"Body","faces":{"tag":"top"},"thickness":0.04,"depth":-0.02,"tag_inner":"in","tag_rim":"rim"},
  {"op":"loop_cut","part":"Body","edge":{"ids":[0]},"cuts":2,"factor":0.5,"tag_edges":"cuts"},
  {"op":"slice","part":"Body","origin":[0,0.1,0],"normal":[0,1,0],"fill":true},
  {"op":"slide","part":"Body","edges":{"tag":"cuts"},"factor":0.2,"correct_uv":true},
  {"op":"bridge_faces","part":"Body","faces_a":{"tag":"in"},"faces_b":{"tag":"rim"},"segments":2},
  {"op":"subdivide","part":"Body","faces":{},"cuts":1},
  {"op":"halve","part":"Body","axis":"x","keep_positive":true},
  {"op":"spin","part":"Body","axis":"y","pivot":[0,0,0],"angle_deg":180,"steps":8},
  {"op":"align","part":"Body","verts":{},"y":0.0},
  {"op":"rotate","part":"Body","verts":{},"axis":[0,1,0],"angle_deg":15,"pivot":[0,0,0]},
  {"op":"scale","part":"Body","verts":{},"factor":[1.0,1.2,1.0]},
  {"op":"merge_by_distance","part":"Body","dist":0.0005},
  {"op":"recalc_normals","part":"Body"},
  {"op":"delete_faces","part":"Body","faces":{"tag":"in"}},
  {"op":"dissolve_edges","part":"Body","edges":{"tag":"cuts"}},
  {"op":"cap_hole","part":"Body","near":[0,0,0],"mode":"strip"},
  {"op":"circle_hole","part":"Body","near":[0,0,0],"radius":0.15,"flatten":true},
  {"op":"grid_fill","part":"Body","near":[0,0,0],"span":4,"smooth":true,"relax":2},
  {"op":"knife_project","part":"Body","frame":{"view":"front","tile_size":256},"contour":[[64,64],[192,64],[192,192],[64,192]],"closed":true,"tag_edges":"cut","tag_inside":"panel"},
  {"op":"shrinkwrap","part":"Body","target_part":"Target","mode":"nearest_surface","offset":0.002,"blend":1.0},
  {"op":"lattice","part":"Body","resolution":[2,2,2],"controls":[{"index":[0,1,0],"offset":[0,0.1,0]}],"strength":1.0},
  {"op":"mesh_deform","part":"Body","cage":"Cage","deformed":"CageDef","strength":1.0,"samples":24},
  {"op":"loft","name":"Lofted","sections":[{"points":[[0,0,0],[1,0,0],[1,0,1],[0,0,1]]},{"points":[[0,1,0],[0.8,1,0],[0.8,1,0.8],[0,1,0.8]]}],"closed":true,"caps":true,"segments":16,"steps":4},
  {"op":"boolean","part":"Body","cutter_part":"Cutter","mode":"difference","quadrangulate":true,"remove_cutter":true},
  {"op":"uv_unwrap","part":"Body","method":"lscm","margin_px":4,"atlas_size":1024}
]
```

## 2. Теги, флаги рёбер/граней, модификаторы и `voxel_remesh`

`tag_faces`, `tag_edges`, `tag_verts`, `set_crease`, `set_sharp`, `set_seam`, `set_smooth`, `add_modifier`, `apply_modifiers`, `voxel_remesh`, `generate_lods`:

```json
[
  {"op":"tag_faces","part":"Body","tag":"top","query":{"facing":"+Y"}},
  {"op":"tag_edges","part":"Body","tag":"hard","query":{"sharp_deg":60}},
  {"op":"tag_verts","part":"Body","tag":"base","query":{"y":[null,0.01]}},
  {"op":"set_crease","part":"Body","edges":{"tag":"hard"},"crease":0.8},
  {"op":"set_sharp","part":"Body","edges":{"tag":"hard"},"sharp":true},
  {"op":"set_seam","part":"Body","edges":{"tag":"hard"},"seam":true},
  {"op":"set_smooth","part":"Body","faces":{},"smooth":true},
  {"op":"add_modifier","part":"Body","modifier":{"type":"mirror","axis":"x","clip":true,"merge_dist":0.001}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"subdivision","levels":2,"use_creases":true}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"solidify","thickness":0.015,"offset":0.0,"fill_rim":true}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"bevel","width":0.005,"segments":2,"angle_deg":45}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"array","count":4,"offset":[0.5,0,0]}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"decimate","ratio":0.5}},
  {"op":"add_modifier","part":"Body","modifier":{"type":"weighted_normals","auto_smooth_deg":60}},
  {"op":"apply_modifiers","part":"Body"},
  {"op":"voxel_remesh","part":"Body","merge_parts":["EarL","EarR"],"voxel_size":0.02,"smooth_union_k":0.01,"smooth_iterations":2,"project_to_source":true,"max_grid_res":128},
  {"op":"generate_lods","part":"Body","ratios":[0.5,0.25,0.1]}
]
```

## 3. Риг из шаблона, авто-скиннинг, клипы, корректоры и динамика

`rig_from_template` (`humanoid`, `quadruped`, `chain`), `auto_skin`, `corrective`, `motion_clip`, `dynamics`:

```json
[
  {"op":"rig_from_template","template":"humanoid","height":1.75},
  {"op":"rig_from_template","template":"quadruped","length":1.2,"height":0.85},
  {"op":"rig_from_template","template":"chain","prefix":"Tail","start":[0,0.9,0.2],"end":[0,0.5,0.9],"count":4},
  {"op":"auto_skin","part":"Body","falloff_power":3.5,"smooth_iterations":4,"visibility_check":true,"max_influences":4},
  {"op":"corrective","morph":"ElbowFix","drivers":[{"bone":"Lower","axis":2,"range":[0,65,125]}],"weight":1.0},
  {"op":"motion_clip","name":"Wave","keys":[{"time":0.0,"pose":{"Upper":[0,0,0]}},{"time":0.5,"pose":{"Upper":[0,0,45]}}]},
  {"op":"dynamics","layers":[{"part":"Skirt","pins":["belt"],"colliders":["Thigh"]}],"colliders":[{"name":"Thigh","parent":"Left","radius":0.08,"end_radius":0.06}]}
]
```

## 4. Одежда, механика, покраска и референсы (дополнительные примеры)

`pattern`, `trim`, `sketch`, `boolean_stack`, `lathe`, `path_array`, `decal`, `paint`, `contour_drag`, `apply_fit`:

```json
[
  {"op":"pattern","name":"Skirt","panels":[{"name":"Front","outline":[[-0.2,0],[0.2,0],[0.3,-0.5],[-0.3,-0.5]]}],"seams":[],"subdivisions":8},
  {"op":"trim","name":"HemCord","path":[[-0.3,0,0],[0,0,-0.1],[0.3,0,0]],"kind":"cord","radius":0.005,"segments":8},
  {"op":"sketch","name":"Plate","points":[[0,0],[1,0],[1,0.5],[0,0.5]],"boundary":[0,1,2,3],"dimensions":{"w":1.0},"constraints":[{"kind":"fixed","point":0,"at":[0,0]},{"kind":"horizontal","points":[0,1]}],"depth":0.05},
  {"op":"boolean_stack","name":"Bracket","base":"Plate","cutters":[{"part":"Hole","mode":"difference"}],"hide_inputs":true},
  {"op":"lathe","name":"Ring","profile":[[0.1,0.0],[0.12,0.0],[0.12,0.04],[0.1,0.04]],"segments":32,"closed":true,"sharp_deg":48},
  {"op":"path_array","name":"Studs","source":"Stud","path":[[0,0,0],[0.5,0,0],[1.0,0,0]],"count":5,"align":true,"roll_deg":0},
  {"op":"decal","part":"Body","frame":{"view":"front","tile_size":256},"rect":[96,96,64,64],"texture":0,"size":512,"opacity":1.0},
  {"op":"paint","part":"Body","size":512,"channel":"albedo","layers":[{"name":"Base","strokes":[{"points":[[0,0,-0.5]],"radius":0.15,"color":[220,120,80]}]}]},
  {"op":"contour_drag","part":"Body","frame":{"view":"front","tile_size":256},"from":[120,128],"to":[134,128],"radius":24},
  {"op":"apply_fit","parts":[{"part":"Body","count":8,"topology":"hash","positions":[{"vertex":0,"from":[0,0,0],"to":[0.01,0,0]}]}]}
]
```

## 5. Процедурное моделирование (`M-54–M-61`)

`field`, `geo_graph`, `scatter`, `panelize`, `architecture`, `foliage`, `route_cable`, `damage`:

```json
[
  {"op":"field","part":"Body","field":{"type":"height","axis":"y","min":0.0,"max":1.0},"action":{"kind":"displace","amount":0.05}},
  {"op":"geo_graph","output_part":"Column","output_node":"out","nodes":[
    {"id":"base","op":"cylinder","radius":0.3,"height":2.0,"segments":16},
    {"id":"out","op":"transform","input":"base","translate":[0,1,0]}
  ]},
  {"op":"scatter","target_part":"Ground","source_part":"Rock","output_part":"Rocks","count":24,"seed":7,"min_spacing":0.35,"align_to_normal":true,"scale_min":0.7,"scale_max":1.3},
  {"op":"panelize","part":"Wall","faces":{"facing":"-Z"},"gap":0.01,"groove_depth":0.02,"frame_width":0.03,"frame_depth":0.01,"panel_tag":"panel","seam_tag":"seam"},
  {"op":"architecture","output_part":"House","footprint":[[-3,-2],[3,-2],[3,2],[-3,2]],"floors":2,"floor_height":3.0,"wall_thickness":0.25,"roof":{"style":"gable","pitch_deg":30,"overhang":0.3}},
  {"op":"foliage","output_part":"Tree","preset":"deciduous","season":"autumn","seed":11,"trunk_height":3.5,"branch_levels":3},
  {"op":"route_cable","output_part":"Cable","waypoints":[[0,1,0],[1,1,0.5],[2,0.8,0]],"obstacle_parts":["Wall"],"style":"cable","radius":0.02,"sag":0.15,"brackets":true},
  {"op":"damage","part":"Wall","output_part":"WallDamaged","seed":5,"chips":8,"chip_depth":0.03,"cracks":3,"dents":2}
]
```

## 6. Покраска по пути, текстуры, проекции, trim sheets, нормали и конструктор кистей (`M-63–M-68`, `M-102`, `M-107`)

`paint_path`, `proc_texture`, `smart_material`, `project_texture`, `trim_strip`, `photo_to_normal`, `build_brush`:

```json
[
  {"op":"paint_path","part":"Strap","source":"polyline","points":[[-0.08,0,0],[0.08,0,0]],"offsets":[-0.006,0.006],"radius":0.002,"brush":"builtin:stitch"},
  {"op":"proc_texture","name":"Bricks","width":512,"height":512,"meters_per_tile":2.0,"pattern":{"kind":"brick","rows":8,"cols":4},"material":0,"generate_normal":true,"normal_strength":2.0},
  {"op":"smart_material","part":"Body","material":0,"kind":"edge_wear","resolution":256,"intensity":0.8,"threshold":0.35,"color":[0.75,0.72,0.68]},
  {"op":"project_texture","part":"Body","material":0,"source_texture":0,"mode":{"mode":"triplanar","scale":1.0,"sharpness":4.0},"resolution":256,"preview_seams":false},
  {"op":"trim_strip","output_part":"Molding","atlas":{"name":"Trim","width_m":1.0,"height_m":1.0,"bands":[{"name":"Lip","v_min":0.0,"v_max":0.25,"physical_width_m":0.15,"tile_length_m":1.0}]},"band":"Lip","path":[[0,0,0],[1,0,0],[1,0,1]],"closed":false,"cap":"flat"},
  {"op":"photo_to_normal","source_texture":0,"output_name":"PhotoNormal","material":0,"strength":2.0,"equalize_lighting":true,"invert_y":false,"tileable":true},
  {"op":"build_brush","name":"RustTip","size_px":64,"tips":[{"name":"Dot","shape":"circle","hardness":0.7,"weight":1.0}],"tip_selection":"sequential","grain":{"kind":"fbm_noise","frequency":8,"octaves":4},"grain_strength":0.4,"seed":42}
]
```

> **Известное ограничение (`uv_op`, `M-67`):** `RecipeStep::UvOp` оборачивает `uv_ops::UvOpStep` (внутренний enum `UvOpKind` также использует `#[serde(tag = "op")]`), поэтому в одном JSON-объекте шага возникает конфликт двух ключей `"op"`. Пока это не исправлено, расширенные операции UV (`stitch`, `straighten`, `relax`, `equalize_density`, `pack_islands`, `transfer_textures`) вызываются через Rust API `zengine_model::uv_ops::apply_uv_op`, а в рецептах и CLI используйте `uv_unwrap` / `zengine model uv`.

## 7. Упаковка, оптимизация, сокеты, pivot и импосторы (`M-84`, `M-90`, `M-91`, `M-94`, `M-111`)

`pack_asset`, `optimize`, `add_socket`, `set_pivot`, `bake_impostor`:

```json
[
  {"op":"pack_asset","name":"PropPacked","max_draw_calls":2,"max_atlases":1,"atlas_size":1024,"mip_levels":4,"lod_ratios":[0.5,0.25],"auto_unwrap":true,"bake_ao":true},
  {"op":"optimize","max_tris":5000,"max_texture_size":1024,"max_error":0.01,"preserve_uv_seams":true},
  {"op":"add_socket","name":"Grip","kind":"grip","position":[0,0.1,0],"rotation_deg":[0,0,0],"parent_part":"Body"},
  {"op":"set_pivot","part":"Body","mode":{"mode":"base_center"}},
  {"op":"bake_impostor","mode":"octahedral","grid_cols":4,"grid_rows":4,"tile_size":128,"output_part":"Body_Impostor","alpha_cutoff":0.5}
]
```
