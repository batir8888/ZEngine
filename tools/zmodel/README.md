# ZModel

Самостоятельный headless-инструмент 3D-моделирования, скульптинга, риггинга и PBR-текстурирования на языке **Blood**, полностью отделённый от движка ZEngine (реализованы все **Фазы 1, 2 и 3** переноса).

- **Исходный формат:** `.zmodel` (JSON с полигональными частями, стеком неразрушающих модификаторов, весами скининга, скелетом, клипами анимации, кривыми, сокетами, параметрами, ветвящейся историей ревизий, материалами, встроенными PNG-текстурами и опциональным рецептом).
- **Декларативные рецепты:** более 75 операций JSON-рецепта для воспроизводимого моделирования, генерации архитектуры/растительности/одежды/волос/крепежа, риггинга и PBR-текстурирования.
- **Обмен с движком:** стандартный бинарный glTF 2.0 (`.glb`) с преобразованием систем координат (левосторонняя Y-up ZModel/ZEngine ↔ правосторонняя Y-up glTF), встроенными PBR-текстурами, скелетами (`skins`, `JOINTS_0`, `WEIGHTS_0`) и анимациями (`animations`).
- **Осмотр без GPU:** встроенный CPU-рендер многоракурсных контакт-листов (`clay`, `color`, `wireframe`, `normals`, `uv_checker`, `roughness`, `height`), замеры (`measure`), сравнение геометрии (`diff`), инспектор (`inspect`), авторемонт (`repair`) и топологические проверки (`check`, `describe`).

## Сборка и запуск

```powershell
blood check
blood lint
blood test
blood build -o Temp\zmodel.exe
```

## Команды CLI

```powershell
zmodel new <out.zmodel> [--primitive cube|quadsphere|uv_sphere|cylinder|cone|torus|plane] [--name NAME]
zmodel build <recipe.json> <out.zmodel> [--export-glb out.glb] [--sheet sheet.png] [--check] [--json]
zmodel op <model.zmodel> <step.json | @file.json> [--json]
zmodel validate-recipe <recipe.json> [--json]
zmodel describe <model.zmodel> [--json]
zmodel check <model.zmodel> [--max-tris N] [--open] [--json]
zmodel uv <model.zmodel> [--method box|lscm|planar_x|planar_y|planar_z|cylindrical|spherical] [--margin N] [--size N] [--json]
zmodel bake <model.zmodel> [--low PART] [--high PART] [--maps normal,ao,curvature,height] [--size N] [--json]
zmodel sheet <model.zmodel> <out.png> [--mode clay|color|wireframe|normals|uv_checker|roughness|height] [--tile-size N] [--no-wireframe] [--json]
zmodel export <model.zmodel> <out.glb> [--json]
zmodel import <src.glb> <out.zmodel> [--json]
zmodel boolean <model.zmodel> --a PART --b PART --mode union|difference|intersection [--json]
zmodel modifier <model.zmodel> --part PART --kind subdivision|mirror|solidify|bevel|array|decimate|weighted_normals|displace|smooth [--apply] [--json]
zmodel sculpt <model.zmodel> --brush grab|inflate|smooth|flatten|scrape|crease|pinch|clay|draw --point x,y,z [--delta x,y,z] [--radius R] [--strength S] [--symmetry-x] [--json]
zmodel remesh <model.zmodel> [--mode voxel|quad|decimate] [--voxel-size V] [--target-faces N] [--ratio R] [--json]
zmodel lod <model.zmodel> [--ratios 0.5,0.25] [--json]
zmodel rig <model.zmodel> --template humanoid|quadruped|chain [--height H] [--auto-skin] [--json]
zmodel measure <model.zmodel> --metric area|volume|thickness|symmetry|proportion|triangles|radius|gap|coaxial [--other PART] [--json]
zmodel diff <a.zmodel> <b.zmodel> [--json]
zmodel repair <model.zmodel> [--mode all|winding|hole|slivers] [--json]
zmodel inspect <model.zmodel> --kind vert|edge|face --index N [--json]
zmodel history <model.zmodel> checkpoint|undo|redo|branch|switch|list [--label L] [--branch B] [--id N] [--json]
zmodel brush list | preview <name> <out.png> [--size N] [--seed N]
zmodel pack <model.zmodel> [--max-tris N] [--size N] [--json]
zmodel calibrate <corrs.json> [--width W] [--height H] [--json]
zmodel schema
```

## Структура проекта

- `geom/` — ядро геометрии (`math_ext`, `bmesh`, `primitives`, `select`, `ops`, `bvh`, `uv`), а также модули Фазы 2: CSG `boolean`, стек `modifiers`, `sculpt` + SDF Surface Nets (`volume`), `remesh` (voxel/quad remesh, QEM `decimate`, `generate_lods`, `transfer`), `arch_trim` (`build_architecture`, `build_trim_strip`).
- `rig/` — `rig.blood` (шаблоны скелетов `humanoid`/`quadruped`/`chain`, цепочки костей, автоскининг, сглаживание весов, LBS-позирование и морфы, клипы анимации, 2-костная IK).
- `gen/` — процедурные генераторы Фазы 3:
  - `curves_surfaces.blood` (`Curve`, Catmull-Rom, `curve_to_mesh`, `lathe`, `loft`, `sweep`, `patch`, `warp`, `lattice_ffd`, `sketch`, `hardware`).
  - `world_generators.blood` (`foliage`, `scatter`, `panelize`, `route_cable`, `damage`, `field`, `geo_graph`).
  - `character_clothing.blood` (`anatomy`, `garment`, PBD `drape`, `groom`, `path_array`).
  - `assembly_ops.blood` (`Socket`, `solve_mate_constraint`, `set_pivot`, `build_collider`, `bake_impostor`, `optimize_and_pack_mesh`).
- `ops/` — топология, контроль и референсы Фазы 3:
  - `topology_review.blood` (`slice`, `halve`, `bridge_faces`, `cap_hole`, `grid_fill`, `triangulate`, `quadrangulate`, `spin`, `symmetrize`, `repair`, `measure_mesh`, `diff_meshes`, `inspect_mesh`, ветвящийся `HistoryLog`).
  - `reference_brush.blood` (`calibrate_camera`, `fit_reference`, `contour_drag`, `project_paint`, 12 процедурных кистей, `smart_material`, `uv_op`).
- `tex/` — PBR-буферы и сэмплирование, бесшовные процедурные текстуры (`noise`), реконструкция нормалей 1:1 (`photo_normal`), проекции (`projection`), запекание карт (`bake`), 3D/2D покраска (`paint`) и стек слоёв (`material_stack`).
- `doc.blood`, `glb.blood`, `check.blood`, `sheet.blood`, `recipe.blood`, `main.blood`, `zmodel_tests.blood` — документ `.zmodel`, экспорт/импорт GLB со скинингом и анимацией, проверки, CPU контакт-листы, рецепты, CLI и тесты.

Полный список реализованных фаз см. в [ROADMAP.md](ROADMAP.md).
