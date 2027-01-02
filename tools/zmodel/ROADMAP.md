# План поэтапного переноса ZModel на Blood

Исходная эталонная ревизия Rust-стека моделирования в `ZEngine` до отделения: коммит **`d2d8751b`** (`rust/crates/zengine-geometry`, `zengine-model-mesh`, `zengine-model-tex`, `zengine-model`).

Все три фазы переноса завершены.

## Фаза 1 — Ядро моделирования, текстурирования, `.zmodel`, GLB и CLI (реализовано)

- **Геометрия и меш (`geom/`):**
  - `BMesh` (вершины, рёбра, полигоны, UV0/UV1, флаги crease/sharp/seam, материалы, smooth/flat, теги граней/рёбер/вершин, веса скининга, морфы, триангуляция, нормали, границы, статистика).
  - Примитивы: `cube`, `quadsphere`, `uv_sphere`, `cylinder`, `cone`, `torus`, `plane`.
  - Селекторы: `all`, `tag`, `material`, `facing` (`+X`/`-X`/`+Y`/`-Y`/`+Z`/`-Z`/`front`/`back`/`top`/`bottom`/`left`/`right`), `box`, `boundary`.
  - Полигональные операции: `transform`, `extrude`, `inset`, `bevel` (с замкнутыми угловыми фасками), `subdivide` (Catmull-Clark), `mirror`, `solidify`, `smooth`, `merge_by_distance`, `flip_normals`, `delete_faces`, `join`.
  - Ускоряющая структура `TriBvh` (пересечение луча и поиск ближайшей точки).
  - UV: `auto_seams`, `box`, `planar_x/y/z`, `cylindrical`, `spherical`, `lscm` (конформная развёртка островов), упаковка островов с полями, проверка UV (`UvReport`).
- **Текстурирование и материалы (`tex/`):**
  - `Pbr` — RGBA-буферы, sRGB ↔ linear (`color`), билинейное сэмплирование, дилатация границ UV-островов, кодирование/декодирование PNG (`image`).
  - `ProcTex` — бесшовные процедурные генераторы на базе пакета `noise`: `gradient`, `cellular` (Voronoi F1 / F2-F1), `fbm_noise`, `wood`, `fabric`, `brick`, `stone`, генерация normal map из высоты.
  - `PhotoNormal` — реконструкция карты нормалей 1:1 по изображению (эквализация освещения, размытие, детализация, оператор Шарра 3×3).
  - `Projection` — трипланарная, планарная, кубическая и цилиндрическая проекция текстур в UV-пространство.
  - `Bake` — запекание карт high→low / self по `TriBvh`: `normal` (tangent-space), `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id` + дилатация швов.
  - `Paint` — 3D (по поверхности через `TriBvh`) и 2D (UV) покраска кистью, интерполяция мазка, режимы смешивания, PBR-каналы.
  - `MaterialStack` — неразрушающий стек слоёв (`Fill`, `Procedural`, `Paint`, `Filter` с масками, прозрачностью, режимами смешивания) и запекание стека в встроенные PBR-карты документа.
- **Документ, рецепты, проверки, предпросмотр, GLB и CLI:**
  - `.zmodel` JSON-документ (чтение/запись, base64-текстуры).
  - Рецепты: валидация, схема, пошаговое исполнение.
  - `check` и `describe`, CPU-рендер контакт-листов, экспорт и импорт `.glb`, CLI `zmodel`.

## Фаза 2 — Модификаторы, скульптинг, ремеш, децимация, LOD и риггинг (реализовано)

- `geom/boolean.blood` — CSG-булевы операции (`union`, `difference`, `intersection`) с BVH-тестом принадлежности и локальным разбиением пересечений.
- `geom/modifiers.blood` — неразрушающий стек модификаторов части (`subdivision`, `mirror`, `solidify`, `bevel`, `array`, `decimate`, `weighted_normals`, `displace`, `smooth`) + `shrinkwrap`, автоматически вычисляемый при рендере, замерах и экспорте.
- `geom/sculpt.blood` — 9 кистей скульптинга (`grab`, `inflate`, `smooth`, `flatten`, `scrape`, `crease`, `pinch`, `clay`, `draw`) с X-симметрией и профилями спада, а также SDF-моделирование объёмами (`ellipsoid`, `box`, `limb`) с чисто-квадовым извлечением поверхности Surface Nets.
- `geom/remesh.blood` — воксельный ремеш (`op_voxel_remesh`), квад-ремеш (`op_quad_remesh`), QEM-децимация (`op_decimate`), генерация LOD-семейств с расчётом отклонения (`generate_lods`, `mesh_deviation`) и перенос UV/весов (`op_transfer_attributes`).
- `geom/arch_trim.blood` — генератор зданий (`build_architecture`: крыши `flat`/`gable`/`hip`/`shed`, этажи, пояски, лестницы) и полосы трим-листов (`build_trim_strip`).
- `rig/rig.blood` + `glb.blood` — шаблоны скелетов (`humanoid`, `quadruped`, `chain`), добавление цепочек костей, автоскининг и сглаживание весов, LBS-позирование с морфами, клипы анимации, 2-костная IK и экспорт `skins` / `JOINTS_0` / `WEIGHTS_0` / `animations` в `.glb`.

## Фаза 3 — Специализированные генераторы, сборки, топология, история и референсы (реализовано)

- `gen/curves_surfaces.blood` — кривые `Curve` (Catmull-Rom), `curve_to_mesh`, `lathe`, `loft`, `sweep`, `patch` (Coons), деформации `warp` (`bend`/`twist`/`taper`/`wave`) и `lattice_ffd`, выдавливание 2D-эскизов (`sketch`), крепёж (`hardware`: `bolt`, `nut`, `screw`, `washer`, `rivet`, `bracket`).
- `gen/world_generators.blood` — деревья и растительность (`foliage`: `deciduous`, `spruce`, `pine`), рассеивание по поверхности (`scatter`), панелизация с пазами (`panelize`), прокладка кабелей с провисанием и скобами (`route_cable`), процедурные повреждения (`damage`), пространственные поля (`field`) и граф геометрии (`geo_graph`).
- `gen/character_clothing.blood` — базовые анатомические болванки (`anatomy`: `head`, `body`, `hand`, `creature`), панели одежды (`garment`), PBD-драпировка с коллизией тела по BVH (`drape`), пряди волос (`groom`) и массив вдоль пути (`path_array`).
- `gen/assembly_ops.blood` — сокеты (`Socket`), сопряжения сборок (`solve_mate_constraint`: `coaxial`/`coplanar`/`fixed`), установка пивота (`set_pivot`), физические коллайдеры (`box`, `sphere`, `capsule`, `convex_hull`), запекание билборд-импосторов (`bake_impostor`) и упаковка/оптимизация ассета под бюджет треугольников (`optimize_and_pack_mesh`).
- `ops/topology_review.blood` — `slice`, `halve`, `bridge_faces`, `cap_hole`, `grid_fill`, `triangulate`, `quadrangulate`, `spin`, `symmetrize`, авторемонт (`repair`), замеры (`measure_mesh`: 11 метрик), дифф поверхностей (`diff_meshes`), инспектор элементов (`inspect_mesh`) и ветвящаяся история ревизий (`HistoryLog`: `checkpoint`/`branch`/`undo`/`redo`/`switch`).
- `ops/reference_brush.blood` — калибровка камеры по 3D↔2D точкам (`calibrate_camera`), подгонка по референсам (`fit_reference`), `contour_drag`, экранная проекция краски (`project_paint`), библиотека 12 процедурных кистей (`list_brushes`, `build_brush_tip`, `brush_preview`), маски смарт-материалов (`edge_wear`, `dirt`, `dust`, `proximity`) и финишные UV-операции (`relax`, `straighten`, `equalize_density`, `pack_islands`).
