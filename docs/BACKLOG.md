# Бэклог

Известные ограничения движка, крупные задачи и решения пользователя по ним.
Длинные протоколы замеров, A/B-таблицы и отклонённые эксперименты складывать в `docs/bench-log/YYYY-MM.md` (архив за ноябрь — [docs/bench-log/2026-11.md](bench-log/2026-11.md)), чтобы этот файл оставался коротким и не конфликтовал между параллельными сессиями.

Статусы:

- **решено** — пользователь решил, работать по решению;
- **направление** — пользователь склоняется, но плана нет: перед началом составить план и согласовать его;
- **открыто** — решения нет, браться можно по просьбе пользователя;
- **отложено** — сознательно не делаем сейчас.

Закрытый пункт удалять в том же коммите, который его закрыл (история остаётся в git).

Базовая картина производительности (подробности в [bench-log/2026-11.md](bench-log/2026-11.md)): в реальной игре (Norilsk Night Shift, SnowLevel, 1080p) кадр на десктопе упирается в GPU (свет, тени, GI); BigWorld ~2,69 мс, Meshes5k ~2,87 мс. Пункты «Архитектуры» ограничивают рост масштаба, а не текущий FPS.

## Решения

| Тема | Статус | Что это значит |
|---|---|---|
| Паритет API с Unity | решено: не цель | `API_GAP.md` — справочник, а не план; API добавляется по запросу игр или задач |
| Совместимость с C++-версией | решено: снята | Форматы меняются через `ProjectVersion`; старые соглашения (`Library/Imported`, `EditorApp`, Yoga 3.2.1, коды клавиш Win32) менять по месту, когда мешают |
| wgpu и naga | решено: ушли | Windows: свои D3D12 и Vulkan; Linux: свой Vulkan; веб: свои WebGPU и WebGL 2 (`glow`). wgpu нет; `naga` вынесен в `zengine-shader-web` (только редактор, в плеерах и `zengine-render` нет) |
| Целевые платформы | решено | Windows основная, Linux и Web поддерживаются; macOS и мобильные платформы отложены |
| Модель пользователя Unity | решено: оставляем | Оставляем GameObject / Component / Inspector / префабы / MonoBehaviour, не копируя внутренности |
| Entities, Jobs, Burst, Collections | решено: развивать | Нативное Rust-ядро (`zengine-ecs`: 16 KiB SoA-чанки с `#[repr(C)]` layout, запросы, ECB, трансформы, батчинг рендера, двусторонний мост `GameObject ↔ Entity` и шина событий) + совместимый C#-фасад (`NativeApi::ecs_op`) |
| Границы `zengine-model` и UI | решено: headless | Развиваем как headless-инструмент (CLI / JSON / C#) для AI-агентов и генераторов, включая процедурный граф (`M-54–M-61`) и normal map 1:1 по фото (`M-68`); встроенный 3D/texture-редактор в `zengine-editor`, анатомия уровня MetaHuman (`M-70–M-77`), CAD-кинематика (`M-36`), NURBS (`M-49`) и фотограмметрия (`M-38`, `M-39`) — не цель |
| Rapier | отложено | Остаётся; вернуться, если физика станет узким местом на больших островах тел |
| Отладчик C# | отложено | Интеграцию отладчика CoreCLR сейчас не делаем |
| Слои Terrain и мультиплеер | отложено | Добавлять по запросу конкретных игр |
| Мост C# ↔ движок | решено | Свойства компонентов и сервисы вызываются по интернированным ключам (`prop_key`/`prop_get_k`/`prop_set_k`, `service_key`/`service_k`), горячие числовые пути — типизированными слотами (`ShaderOp`, `SceneOp`, `UiOp`, `P2dOp`, …); строковые/JSON-сервисы (UI Toolkit, тайлмапы, редактор) остаются строковыми по содержимому |

## Графика

### G-3. Multi-draw indirect и подготовка батчей на GPU

Статус: отложено (десктопный MDI + bindless завершён 2026-12-03). Сделаны: общий пул мешей и пул лайтмап-мешей (`mesh_pool.rs`), MDI для простых и bindless cutout-кастеров теней (`shadow_pass`), SIMD-подписи кастеров (`CasterKeys`), bindless-текстуры и таблица материалов (`t34`) для обычных (`PooledRuns`) и лайтмап-объектов (`PooledLmRuns`, `VSMeshLMInst`) на D3D12 и Vulkan с выровненной сортировкой `ListOrders` и запасным путём для старых GPU, WebGPU и WebGL 2 (`ZENGINE_BINDLESS=0` для A/B). На `Mats300` `CPU.Opaque` 0,594 → 0,091 мс (−84,8 %), `GPU.Opaque` 0,321 → 0,145 мс (−52,8 %); на `SnowLevel` (200 лайтмап-объектов) `CPU.Opaque` −45,9 % (D3D12) / −54,6 % (Vulkan); подробности в [bench-log/2026-12.md](bench-log/2026-12.md). Count buffer на GPU и WebGL `WEBGL_multi_draw` проверены и отклонены.

- Отложено: исследование meshlets / mesh shaders / DGC / Work Graphs. (WebGPU Render Bundles и не-bindless батчинг лайтмап `VSMeshLMInst` реализованы 2026-12-06.)

## Моделирование для агентов

Статус: открыто. Реализованные [сценарии M-1–M-30](MODELING-WORKFLOWS.md), [проверка моделей, история и схема](MODELING-REVIEW.md), [параметрические сборки](MODELING-ASSEMBLIES.md), [подгонка по референсам](MODELING-REFERENCES.md) и [команды студии](MODELING-STUDIO.md) описаны отдельно; полный план развития вынесен в [дорожную карту моделирования](MODELING-ROADMAP.md), детали покраски и кистей — в [план текстурирования](MODELING-TEXTURING-PLAN.md).

- **M-37, M-40–M-43. Подгонка по референсам.** Сделано, в `main` (`4f12a00`): `model calibrate`, `model fit`, `symmetrize`, исправление обрезки ответов C# после 1023 байт и [пример](MODELING-REFERENCES.md).
- **M-44–M-48. Операции с сеткой.** Сделано, в `main` (`4f12a00`): `knife`, `grid`, `slide`, `lattice`, `mesh_deform` и `loft` подключены в рецептах, схеме, сборках и тестах `topology::`.
- **M-51. Локальная детализация скульптур.** Сделано: локальное подразделение Catmull–Clark (`modifiers::catmull_clark_local`) со сшивкой границы без T-стыков и разрывов, поле `region` (`FaceQuery`) в `multires` (до 8 уровней с оценкой бюджета по выбранному участку и экономным `edit_level` без клонирования `BMesh`), тесты `detail::`.
- **M-52. Автоматическая квад-ретопология.** Сделано (`cf34ef0`): модуль `quad_remesh.rs` и операция `quad_remesh` (4-RoSy поле по оператору формы с ограничениями по острым рёбрам и направляющим кривым/ломаным, тангенциальная релаксация, проекция через `TriBvh`, привязка острых рёбер и углов, тесты `quad_remesh::`).
- **M-53. Кривые Безье.** Сделано (`60da8a5`): примитив `Curve`/`Spline`/`BezierPoint` в `.zmodel`, де Кастельжо `split`, адаптивное `flatten`, `length`, `closest_param`, `recalc_handles`, операции `curve`, `curve_edit` (включая плоский `offset`) и `curve_to_mesh` на RMF-кадрах `sweep.rs`, тесты `curves::`.
- **M-62. Стек материалов.** Сделано (`8d9ae28`): модуль `material_stack.rs`, хранение редактируемых слоёв (`Fill`, `Paint`, `Group`, `Filter`, `LayerMask`) в `ModelMaterial::layers` внутри `.zmodel`, операция `material_layer` (`add`, `remove`, `reorder`, `set`, `duplicate`, `paint`, `mask_paint`, `rebake`), сравнение до/после `compare_layer` по всем каналам, интеграция с историей, тесты `material_stack::`.
- **M-102. Линии и узоры.** Сделано (`2e20260`): модуль `paint_path.rs` и операция `paint_path` (источники `curve`, `polyline`, `edges`, `seams`, `edge_tag`, `face_border`, параллельные смещения `offsets`), режимы `chain` (равномерный шаг без дублирования начала на замкнутом контуре), `ribbon` и `stretch` в `paint/placement.rs`, тесты `paint_tools::`.
- **M-103. Материальные кисти.** Сделано (`41a6e6d`): поканальные настройки `channel_opts` (сила, инверсия, смешивание, блокировка, своя альфа-маска), поворот касательных нормалей с углом отпечатка, генерация нормалей из высоты `height_to_normal_scale` (Собель) и раздельное редактирование прозрачности `alpha_value` в `pbr_paint`, тесты `paint_tools::`.
- **M-104. Маски и заливка.** Сделано (`900b394`): селекторы `MaskSelector` (`color` с опциональной заливкой `contiguous_seed`, `connected` для изоляции соприкасающихся оболочек, `faces`, `material`, `uv_island`, `stencil`), режимы кисти маски `MaskMode` (`add`/`subtract`/`restore`/`replace`) и морфология/растушёвка (`expand_px`/`shrink_px`/`feather_px`) в `material_stack.rs`, тесты `material_stack::`.
- **M-105. Ретушь.** Сделано (`1ba0b24`): инструменты `erase` (включая `LayerStroke::erase`), `restore`, `dodge`, `burn`, `hue_sat`, `heal` (подгонка тона по локальному среднему) и переключатель `clone_aligned` (фиксированный / смещаемый источник) в `paint.rs`/`composite.rs`/`material_stack.rs`, тесты `paint_tools::`.
- **M-106. Бесшовная покраска в 3D и UV.** Сделано: единый режим `PaintSpace` (`surface`/`uv`) в `Paint` и `PbrPaint`, радиальная симметрия `RadialSymmetry` в `stroke.rs`, автоматическая диагностика UV-атласа `paint::diagnose_uv_paint` (швы, растяжение, перекрытия/зеркальные острова с предупреждением, поля под mip-уровни), тесты `paint_tools::`.
- **M-108. Скорость покраски и частичный пересчёт.** Сделано (`89587e9`): 3D-AABB отсечение треугольников и `WorkBuf::Sparse` в `paint.rs`/`composite.rs`, частичная дилатация `dilate_image_subregion`, общая растеризация и `PaintBatch` для `PbrPaint` и истории (`execute_paint_batch`, быстрый `redo`, `edit_paint_revision`), отчёт `dirty_rect`, замеры 1К/2К/4К в [bench-log/2026-12.md](bench-log/2026-12.md).
- **M-111. Универсальная упаковка игрового ассета (`model pack`).** Сделано: модуль `pack.rs`, шаг `pack_asset`, RPC `model.pack` и команда CLI `zengine model pack` (сборка многодетальной модели в бюджет `max_draw_calls`/`max_atlases`, контроль `texels_per_meter`, авто-развёртка, запекание AO, генерация LOD), тесты `game_ready::`.
- **M-110. Живая связка `.zmodel` ↔ сцена редактора.** Сделано: `sync_model_instances` и `check_for_model_changes` в `zengine-anim/src/model.rs` (перестройка дочерней иерархии модели при сохранении `Transform` и пользовательских дочерних объектов корня), автообновление сцены редактора по file watcher и после live RPC `model.*` (`zengine-editor-core`), инспектор `.zmodel` с кешируемой сводкой частей/материалов/слоёв/скелета/рецепта, drag-and-drop в сцену и кнопками **Reload & Sync Scene** / **Export GLB** (без отдельного GUI-редактора моделирования). Все задачи P1 из [дорожной карты](MODELING-ROADMAP.md) выполнены.
- **P2 (M-54–M-69, M-84, M-89–M-96, M-107).** Выполнено полностью: процедурное моделирование (`fields.rs`, `geo_graph.rs`, `scatter.rs`, `panelize.rs`, `arch.rs`, `foliage.rs`, `routing.rs`, `damage.rs`), материалы/проекции/UV/библиотека (`proc_tex.rs`, `smart_material.rs`, `projection.rs`, `trim_sheet.rs`, `uv_ops.rs`, `photo_normal.rs`, `library.rs`, `brush_builder.rs`) и подготовка игровых ассетов (`optimize.rs` + `zengine model optimize`, `colliders.rs`, `sockets.rs`, `prefab_export.rs`, `impostor.rs`). Подробности в [дорожной карте](MODELING-ROADMAP.md).

## Огромные миры

Статус: открыто. Выводы и замеры из эксперимента с хвойным лесом 1×1 км (`ConiferousForest`, 8 898 объектов / 16 151 рендер-сущность, 25 моделей, 1280×720, D3D12, RTX 4050).

- **W-1. Стриминг мира, тайловый `Terrain` и иерархический LOD (HLOD).** Один `Terrain` ограничен `resolution <= 513` (`zengine-scene/src/components/terrain.rs`, `Terrain::describe`), а сцена загружается целиком; дальние деревья до 750–1000 м рисуются с полной геометрией. Нужно: тайловый `Terrain` со сшивкой границ и геомипмапом, потоковая загрузка/выгрузка чанков мира по дистанции, поддержка `LODGroup` и импосторов (cross-card / octahedral) внутри `InstanceBatch` с переключением LOD прямо в `renderer/own/instance_cull.rs`.
- **W-2. Редакторский Foliage/Scatter-инстансер и per-instance `tint`.** В `zengine-render/src/cb.rs` (`InstanceData`) хранятся только `world` и `normal` без `tint`: индивидуальный цвет на `MeshRenderer` срывает автоинстансинг (`CPU.Items ≈ 3,60 мс`, `CPU.Opaque ≈ 3,80 мс` на 16 118 `GameObject`). Перенос 16 151 сущностей в ECS `RenderMesh` (`Scene::instances` → `instance_cull.rs` + `ExecuteIndirect`, 37 батчей) дал `CPU.Items` `3,60 → 0,049 мс` (×73), `CPU.Opaque` `3,80 → 0,11 мс` (×34), `CPU.Shadows` `0,85 → 0,15 мс` (×5,6), но в Edit Mode ECS-батчи не видны. Нужно: добавить компактный `tint`/вариацию в `InstanceData`, сделать компонент-инстансер растительности (видимый и редактируемый в Edit Mode без тысяч `GameObject` в иерархии) и авто-батчинг статических `MeshRenderer`.
- **W-3. Тени и альфа-вырез (`Cutout`) для плотной растительности.** После переноса на ECS MDI кадр упёрся в GPU: `GPU.Shadows ≈ 7,73 мс`, `GPU.Opaque ≈ 5,54 мс` из-за тысяч двусторонних `Cutout`-крон (отключают Early-Z в каскадах теней и дают высокий overdraw). Нужно: дистанция и LOD отсечения теней для `Cutout`-батчей, непрозрачные упрощённые shadow-proxy для крон, настройка дальних каскадов CSM под открытые пространства 1+ км и alpha-to-coverage / оптимизация depth pre-pass.
- **W-4. Предкомпилированный `TerrainSplat` и anti-tiling для больших ландшафтов.** В `zengine-render/src/renderer/frame.rs` (`BUILTIN_TERRAIN_SPLAT_REF`) 4-слойный сплатмап компилируется через `DXC`; в плеере без доступного `dxc` (или при ошибке компиляции) террейн откатывается к белому материалу (пришлось использовать один затайленный `Standard`-материал `uvRepeat: 160`). Нужно: предкомпилировать `builtin:TerrainSplat` в поставку плеера и редактора, добавить anti-tiling (стохастическое/макро-смешивание) и смешивание слоёв по уклону/высоте.
- **W-5. Растительность и альфа-вырез в `zengine-model`.** `foliage.rs` генерирует ветки с 4 непрозрачными квадами на кончиках без альфа-текстур, а `pack.rs` (`model pack`) сливает непрозрачный ствол и `Cutout`-листву в один непрозрачный атлас. Нужно: сохранять раздельные слоты `Opaque` + `Cutout` (`double_sided`) в `model pack`, добавить хвойные пресеты (ярусные мутовки ели, зонтичная сосна) и автоматический экспорт LOD + импосторов под `InstanceBatch`.

## Долг

- **Подгонка по референсам.** В `zengine-model/src/calibration.rs` функция `Calibration::solve` рассчитана на квадратный кадр, центральную проекцию без дисторсии и некомпланарные ориентиры. В `reference_fit/solve.rs` проверяются ориентация треугольников и ошибка проекции исходной сетки. Пересечения с одеждой и другими деталями проверяйте отдельно через `model check`. В `symmetry.rs` при достройке защищаются целые острова, при балансировке — отдельные вершины.
- **Пересчёт сборок.** В `zengine-model/src/assembly/graph.rs` функция `propagate` защищает ручные изменения сетки при обновлении генератора. Для сохранения таких изменений деталь приходится отсоединять через `detach`. Автоматический перенос операций редактирования на изменённую топологию пока отсутствует. В `assembly/mate.rs` касание вычисляется по опорной точке сетки и плоскости цели.
- **Повторная сборка GLB.** `zengine-model/src/import.rs`, `from_asset` восстанавливает редактируемую сетку через `rig::bmesh_from_render_meshes`. В кадре моргания [Juniper](modeling/portrait.json) на 0,25 с исходный `.zmodel` и первый GLB совпали пиксель в пиксель. После `model from-asset` и повторного экспорта средняя абсолютная разница составила 0,30 из 255 на канал, максимум 150 (D3D12, `front` и `persp`, плитка 384). С `--no-quadrangulate` средняя разница составила 0,28. Для дальнейшей правки сохраняйте `.zmodel`.
- **Квад-ретопология открытых сеток (`M-52`, `zengine-model/src/quad_remesh.rs`, `quad_remesh_with_polylines`):** базовая сетка строится через SDF + Surface Nets (`voxel_remesh`), поэтому операция требует замкнутый меш (`boundary_edges == 0`) и отклоняет открытые поверхности с явной ошибкой; UV, веса и морфы сбрасываются.
- **Морфы и деформер вершин (`Morphs::of` / `Morphs::of_mesh`):** чистые blend shapes (до 64 форм) считаются на GPU в compute-шейдере `CSMorph` без перезаливки VB; CPU-путь остался для `VertexDeformer` / `Cloth` (пересчитывает нормали поворотом по поверхности) и WebGL 2 без compute; морфы и анимации весов из glTF работают на `SkinnedMeshRenderer` и `MeshRenderer`.
- **Второй UV и Detail maps:** второй UV (`uv1`) работает у `SkinnedMeshRenderer` и у не-скинненых `MeshRenderer` без лайтмапов; Detail maps работают в Standard, имеют хелперы в `ZEngine.hlsl` (`ZEngineDetailMask`, `ZEngineApplyDetailAlbedo`, `ZEngineApplyDetailNormal`) для пользовательских шейдеров и импортируются из glTF (`KHR_materials_detail` / `ZENGINE_materials_detail` / `extras`); осталось: `MeshRenderer` с лайтмапами делит слот `uv2`, `TEXCOORD_2+` не импортируются.
- **Сглаживание (Auto = SMAA 1x, FXAA, FastTAA, TAA = FSR 3.1 scale 1):** SMAA поддерживает поиск диагоналей и защиту мелкой высококонтрастной шахматки (`SmaaDiagWeights`, `SmaaIsChecker`), добавлен лёгкий однопроходный `Antialiasing::FastTaa` (тест `fast_taa_converges_and_smooths_edges`); осталось: камеры поверх чужого кадра или в текстуру используют SMAA, сглаживание идёт после каждой камеры, MSAA нет.
- **Хвосты своих бэкендов (D3D12 / Vulkan / WebGPU / WebGL 2):**
  - Vulkan: shared-блоки растут адаптивно (`16→32→64 MiB` device-local, `4→8 MiB` host-visible), `DEVICE_ADDRESS` включается только для буферов, `build_accel` синхронизирует все шейдерные стадии; барьеры после сборки AS всё ещё не доказываются слоем Khronos syncval.
  - WebGL 2: без compute/теней/зондов, линковка освещённой программы 5–7 с.
- **Ручные проверки сборок (хвосты закрытых B-1, B-4, B-6):**
  - Текстуры ETC2/ASTC (KTX2) не проверены на реальных мобильных устройствах.
  - Веб-сборка: перепроверить тяжёлые кадры с перекрывающимися локальными лампами на реальном Intel UHD после улучшений `light_clusters.rs`; вручную проверить кэш сборки (Cache API) в Firefox и Safari на реальных устройствах.
