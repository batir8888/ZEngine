# План поэтапного переноса ZModel на Blood

Исходная эталонная ревизия Rust-стека моделирования в `ZEngine` до отделения: коммит **`d2d8751b`** (`rust/crates/zengine-geometry`, `zengine-model-mesh`, `zengine-model-tex`, `zengine-model`).

## Фаза 1 — Ядро моделирования, текстурирования, `.zmodel`, GLB и CLI (реализовано)

- **Геометрия и меш (`geom/`):**
  - `BMesh` (вершины, рёбра, полигоны, UV0/UV1, флаги crease/sharp/seam, материалы, smooth/flat, теги граней/рёбер/вершин, веса скининга, морфы, триангуляция, нормали, границы, статистика).
  - Примитивы: `cube`, `quadsphere`, `uv_sphere`, `cylinder`, `cone`, `torus`, `plane`.
  - Селекторы: `all`, `tag`, `material`, `facing` (`+X`/`-X`/`+Y`/`-Y`/`+Z`/`-Z`/`front`/`back`/`top`/`bottom`/`left`/`right`), `box`, `boundary`.
  - Полигональные операции: `transform`, `extrude`, `inset`, `bevel`, `subdivide` (Catmull-Clark), `mirror`, `solidify`, `smooth`, `merge_by_distance`, `flip_normals`, `delete_faces`, `join`.
  - Ускоряющая структура `TriBvh` (пересечение луча и поиск ближайшей точки).
  - UV: `auto_seams`, `box`, `planar_x/y/z`, `cylindrical`, `spherical`, `lscm` (конформная развёртка островов), упаковка островов с полями, проверка UV (`UvReport`).
- **Текстурирование и материалы (`tex/`):**
  - `Pbr` — RGBA-буферы, sRGB ↔ linear (`color`), билинейное сэмплирование, дилатация границ UV-островов, кодирование/декодирование PNG (`image`).
  - `ProcTex` — бесшовные процедурные генераторы на базе пакета `noise`: `gradient`, `cellular` (Voronoi F1 / F2-F1), `fbm_noise`, `wood`, `fabric`, `brick`, `stone`, генерация normal map из высоты.
  - `PhotoNormal` — реконструкция карты нормалей 1:1 по изображению (эквализация освещения, размытие, детализация, оператор Шарра 3×3).
  - `Projection` — трипланарная, планарная, кубическая и цилиндрическая проекция текстур в UV-пространство.
  - `Bake` — запекание карт high→low / self по `TriBvh`: `normal` (tangent-space), `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id` + дилатация швов.
  - `Paint` — 3D (по поверхности через `TriBvh`) и 2D (UV) покраска кистью, интерполяция мазка, режимы смешивания (`normal`, `multiply`, `screen`, `overlay`, `add`, `subtract`, `darken`, `lighten`, `soft_light`), PBR-каналы.
  - `MaterialStack` — неразрушающий стек слоёв (`Fill`, `Procedural`, `Paint`, `Filter` с масками, прозрачностью, режимами смешивания) и запекание стека в встроенные PBR-карты документа.
- **Документ, рецепты, проверки, предпросмотр, GLB и CLI:**
  - `.zmodel` JSON-документ (чтение/запись, base64-текстуры).
  - Рецепты: валидация, схема, пошаговое исполнение.
  - `check` и `describe` (неманифолдные рёбра, дыры, вырожденные грани, бюджет треугольников, габариты).
  - CPU-рендер контакт-листов (`clay`, `color`, `wireframe`, `normals`, `uv_checker`, `roughness`, `height`, многоракурсные сетки PNG).
  - glTF 2.0 Binary (`.glb`) экспорт и обратный импорт с точным зеркалированием X и перестановкой обхода треугольников для совместимости с ZEngine.
  - CLI `zmodel` со всеми базовыми командами и `--json`.

## Фаза 2 — Модификаторы, скульптинг, ремеш, децимация, LOD и риггинг

Перенос из `zengine-geometry` и `zengine-model-mesh` (ревизия `d2d8751b`):

- `boolean` — CSG-булевы операции (`union`, `difference`, `intersect`).
- `modifiers` — неразрушающий стек модификаторов части (`Subdivision`, `Mirror`, `Solidify`, `Bevel`, `Array`, `WeightedNormals`, `Displace`, `Shrinkwrap`, `Smooth`).
- `sculpt`, `stroke`, `multires`, `detail`, `volume` — кисти скульптинга, многоуровневая детализация, воксельный объём.
- `remesh`, `quad_remesh`, `decimate`, `lod`, `optimize`, `transfer` — воксельный и квад-ремеш, QEM-децимация, генерация LOD-семейств, перенос атрибутов.
- `rig`, `rig_tools`, `motion` — шаблоны скелетов, автоскининг, веса, позы, клипы анимации, коррекционные морфы.
- `arch`, `library`, `trim_sheet` — архитектурные примитивы, библиотека заготовок и трим-листы.

## Фаза 3 — Специализированные генераторы, сборки и референсы

Перенос оставшихся модулей `zengine-model` (ревизия `d2d8751b`):

- `assembly` (`graph`, `mate`, `mount`, `parameters`) — параметрические сборки, сопряжения и воспроизведение правок.
- `garment`, `drape`, `trim`, `fiber`, `groom`, `anatomy` — выкройки, симуляция ткани, окантовки, волосы и базовые формы персонажа.
- `foliage`, `scatter`, `hardware`, `panelize`, `routing`, `damage`, `deform`, `geo_graph`, `loft`, `curve`, `sweep`, `warp`, `surface_tools`, `sketch` — процедурные генераторы окружения, кривых, поверхностей и твёрдотельных деталей.
- `reference`, `reference_fit`, `calibration`, `contour`, `screen` — калибровка камер и подгонка форм по референсным изображениям.
- `brush` (`library`, `pool`, `preview`, `tip`, `update`), `smart_material`, `atlas`, `pack`, `impostor` — переносимые кисти, смарт-материалы, упаковка атласов и импосторы.
- `collision`, `colliders`, `history`, `repair`, `review`, `explain`, `measure`, `profile`, `symmetry`, `topology` (`grid`, `knife`, `slide`) — история ревизий, авторемонт, дифф поверхностей, измерения и топологические ножи.
