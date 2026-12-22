---
name: zengine-world
description: Большие миры, 2D-мир и навигация в ZEngine: Terrain (4-слойный PBR-сплатмап, anti-tiling, смешивание по наклону/высоте, geomipmap LOD со сшивкой границ), FoliageInstancer, WorldStreamer, NavMesh (ZEngine.AI: NavMeshSurface для 3D/2D, NavMeshAgent, NavMeshObstacle carving, OffMeshLink), Tilemap (ZEngine.Tilemaps: Grid, rule/animated tiles, палитры, TilemapCollider2D) и Light2D/ShadowCaster2D.
---

# Мир, навигация и 2D-слои в ZEngine

## Большие миры (`Terrain`, `FoliageInstancer`, `WorldStreamer`)

- **`Terrain`** (`zengine-scene`): карта высот (из текстуры или кистями raise/lower/smooth/flatten в Scene view), коллайдер физики, 4-слойный PBR-сплатмап (`splatmap`, `layer_albedo[4]`, `layer_normal[4]`, `layer_tile[4]`, `layer_roughness[4]`, `layer_metallic[4]`).
  - Процедурный anti-tiling (`anti_tiling`, `macro_scale`, `macro_strength`), смешивание по наклону (`slope_blend/start/end/layer`) и высоте (`height_blend/start/end/layer`).
  - Geomipmap LOD (`lod_distance`, `choose_lod`, `build_lod_geometry`) и бесшовная сшивка границ/нормалей между соседними тайлами (`tile_x`, `tile_z`, `tile_group`, `TerrainNeighbors`, `stitch_tile_group`, `compute_seamless_normals`).
- **`FoliageInstancer`**: GPU-инстансинг тысяч объектов (трава, камни, деревья) без накладных расходов `GameObject` на экземпляр. Поддерживает вариацию масштаба/поворота/оттенка (`seed`, `radius`, `count`, `scale_min/max`, `color_min/max`, `random_yaw`), `shadow_distance`, `shadow_lod_bias` и упрощённый `shadow_proxy_mesh` вместо двустороннего alpha-test в тенях.
- **`WorldStreamer`**: потоковая аддитивная подгрузка/выгрузка чанков `.scene` по расстоянию от якоря/камеры с гистерезисом (`unload_distance >= load_distance`) и покадровым бюджетом (`max_loads_per_tick`, `max_unloads_per_tick`).

## Навигация (`ZEngine.AI`)

- `NavMeshSurface`: воксельное запекание по рендер-мешам или коллайдерам (вся сцена, объём или иерархия, маска слоёв, `cellSize`, режим `is2D` для XY). Ассет `.navmesh`, перестройка в рантайме через `BuildNavMesh()` / `UpdateNavMesh()`.
- Модификаторы и связи: `NavMeshModifier`, `NavMeshModifierVolume`, области и стоимости (`NavMesh.SetAreaCost`, **Navigation → Areas**), `OffMeshLink` (двунаправленные), `NavMeshObstacle` с вырезанием (`carving`) и автоперестроением путей.
- `NavMeshAgent`: скорость, ускорение, торможение, поворот, дистанция остановки, `updateUpAxis`, простое избегание, `CompleteOffMeshLink`. Запросы: `NavMesh.CalculatePath`, `SamplePosition`, `Raycast`.
- Ограничения: сетка воксельная (без полигонизации), избегание без RVO.

## 2D-тайлмапы и 2D-свет

- `ZEngine.Tilemaps`: `Grid` (прямоугольная, гексагональная с острым/плоским верхом, изометрическая), `Tilemap`, `TilemapRenderer` (сортировка через `SortingGroup` и Sorting Layers), `TilemapCollider2D` (слияние смежных ячеек в прямоугольники).
- Тайлы `.tile` (простой кадр, автотайлинг по 8 соседям, анимированный) и палитры `.palette` (окно **Tile Palette**: кисть, прямоугольник, заливка, ластик, пипетка, поворот/отражение).
- `Light2D` и `ShadowCaster2D` (`ZEngine.Rendering.Universal`): глобальный, точечный, спрайт-«печенька», `Freeform` (`shapePath`), карты нормалей спрайтов (`_NormalMap`) и полярные 2D-тени.

## Известные ограничения больших миров

- `InstanceBatch` с несколькими LOD пока отсекается напрямую через `CSInstanceCull` в обход одноуровневого Hi-Z пути.
- Для октаэдрических импосторов (`zengine-model` экспортирует `ZENGINE_impostors`) видозависимый выбор кадра/UV выполняется на стороне материала/шейдера.
- Подробности: `docs/BACKLOG.md` (раздел «Огромные миры»), `docs/COVERAGE.md` (разделы 4.8 и 4.13–4.14).
