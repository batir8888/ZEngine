# Инструменты 3D-моделирования для AI-агентов (`zengine-model`)

Подсистема процедурного и полигонального моделирования встроена в ZEngine (`rust/crates/zengine-model`) и позволяет AI-агентам и C#-скриптам создавать highpoly- и оптимизированные lowpoly-модели, пропсы, hard-surface детали и риггированных персонажей по референсам прямо внутри проекта.

## Архитектура и формат `.zmodel`

- **Полигональное ядро (`BMesh`):** radial-edge граф с квадами, треугольниками и n-гонами, угловыми UV0/UV1, флагами рёбер (`crease`, `sharp`, `seam`), слотами материалов, именованными тегами, весами скиннинга и морф-таргетами (blend shapes), которые автоматически интерполируются при топологических операциях.
- **Формат `.zmodel`:** регистрируется как `AssetType::Model`. Хранит части модели, стеки модификаторов, материалы, встроенные текстуры, скелет и опциональный декларативный JSON-рецепт. Тяжёлые сетки (>8192 вершин) автоматически сжимаются `deflate`.
- **Чистый плеер и веб-сборки:** `zengine-player` (Desktop и Web/Wasm) не линкует `zengine-model`. При сборке игры (`build_pipeline`) каждый `.zmodel` компилируется в компактный бинарный `.glb` (кэшируется в `Library/BuildModels/`) и пакуется в `game.pak` под тем же путём/GUID.
- **Живой редактор:** все команды `zengine model ...` и C# API `ZEngine.Modeling` при открытом редакторе обновляют ассет через `AssetDatabase::invalidate_asset` — модель во вьюпорте перерисовывается на следующем кадре.

## Возможности ядра

| Область | Инструменты |
|---|---|
| Заготовки | `cube`, `quadsphere` (100% квады), `uv_sphere`, `cylinder`, `cone`, `plane`, `torus`, `circle`, `profile` |
| Семантический выбор | `facing` (с допуском), `outer` (отсев внутренних стенок полостей), `x`/`y`/`z`, `near`+`radius`, `extreme`, `boundary`, `sharp_deg`, `seam`, `tag`, `grow`/`shrink`, `edge_loop`, `edge_ring`, `boundary_loops`, строгая проверка `expect` |
| Edit Mode | `extrude`, `extrude_along` (по 3D-пути с parallel-transport фреймом, масштабом, скручиванием, `circle`, Catmull-Rom), `extrude_edges`, `inset`, `bevel` (сегменты + профиль), `loop_cut`, `slice`, `connect`, `subdivide`, `bridge`, `bridge_faces`, `cap` (`strip`/`ngon`/`fan`), `spin` (тело вращения), `move`/`scale`/`rotate`/`align` (с proportional falloff и симметрией), `circle`, `dissolve`, `merge_by_distance`, `collapse`, `halve`, `recalc_normals`, `triangulate`, `quadrangulate` |
| Модификаторы | `Mirror` (клиппинг + сварка), Catmull-Clark `Subdivision` (с semi-sharp `crease` и переносом UV/весов/морфов), `Solidify`, `Bevel`, `Array` (линейный/радиальный), `Decimate` (QEM), `WeightedNormals` |
| Скульпт и ретопология | `grab`, `inflate`, `smooth` (Taubin без усадки и Laplacian), `flatten`, `scrape`, `crease`, `pinch`, `clay`, непрерывные штрихи `stroke`, ось симметрии, маски по тегам, `shrinkwrap` поверх BVH |
| Объём и CSG | **Voxel Remesh** (SDF + Surface Nets → 100%-квад manifold-база, плавное слияние `smooth_union_k`), **CSG Boolean** (`union`, `difference`, `intersection`) |
| Game-Ready | UV-швы (`auto_seams`), проекции (`box`, `planar`, `cylindrical`, `spherical`), конформная развёртка **LSCM** + упаковщик атласов с padding и texel density; **QEM LOD**; многопоточное **запекание карт** highpoly → lowpoly (`normal` MikkTSpace, `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id`) с дилатацией краёв и генерацией `.meta` |
| Персонажи и риг | Шаблоны скелета (`humanoid`, `quadruped`, `chain`), зеркалирование костей `_L`↔`_R`, авто-скиннинг с проверкой видимости и Лапласовой диффузией весов, правка и зеркалирование весов, создание и L/R-разделение морф-таргетов, lossless-импорт готовых `.glb`/`.fbx` |
| Контроль качества и визуализация | `check` / `check_assembly` / `compare_snapshot` (manifold, дыры, нормали, бюджет треугольников, BVH `self_intersect`, `intersect`, `zfight`, `floating` с 3D-координатами проблем); быстрый CPU-рендерер листов видов (4+ вида, полигональная сетка, `clay`/`wireframe`/`normals`/`uv_checker`/`weights`, `highlight`, `focus`, плитки референсов, позы); GPU PBR-лист (`model pbr-sheet` / `--mode pbr`) |

## Работа через CLI (`zengine model`)

```sh
# 1. Сборка по декларативному рецепту с проверкой и листом видов
zengine model build Assets/Recipes/mug.json Assets/Models/Mug.zmodel --check --sheet Temp/mug_v1.png --json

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
```

## Работа из C# (`ZEngine.Modeling`)

```csharp
using ZEngine;
using ZEngine.Modeling;

using var m = ModelSession.Create("Crate", new { kind = "cube", size = new[] { 1f, 1f, 1f } });
m.Inset(new { facing = "+Y", expect = 1 }, thickness: 0.1f, depth: -0.05f, tagInner: "lid")
 .Bevel(new { sharp_deg = 80f }, width: 0.03f, segments: 2)
 .UnwrapUv("lscm");
using var check = m.Check();
m.RenderSheet("Temp/crate.png");
m.Save("Assets/Models/Crate.zmodel");
```
