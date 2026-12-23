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
| Deferred+, 3D DDGI и 2D Radiance Cascades | решено (выполнено 2026-12-22, R&D опционально) | Выполнены `G-4.0..G-4.6` (Deferred+ с `LightMode = "GBuffer"` и `CSDeferredLighting`), `G-5.0..G-5.5` (прокси-кроны, 3D DDGI с тестом Чебышёва и аппаратным `RayQuery` + прокси-BVH fallback), `G-6.1..G-6.3` (изолированные экранные 2D Radiance Cascades для `lights2d`) и `G-7.1..G-7.2`. Опциональные `G-4.7` (Visibility Buffer) и `G-5.6` (ReSTIR GI) остаются как R&D; итоги в [bench-log/2026-12.md](bench-log/2026-12.md) и [RENDER-DEFERRED-GI-PLAN.md](RENDER-DEFERRED-GI-PLAN.md) |

## Графика

### G-3. Multi-draw indirect и подготовка батчей на GPU

Статус: отложено (десктопный MDI + bindless завершён 2026-12-03). Сделаны: общий пул мешей и пул лайтмап-мешей (`mesh_pool.rs`), MDI для простых и bindless cutout-кастеров теней (`shadow_pass`), SIMD-подписи кастеров (`CasterKeys`), bindless-текстуры и таблица материалов (`t34`) для обычных (`PooledRuns`) и лайтмап-объектов (`PooledLmRuns`, `VSMeshLMInst`) на D3D12 и Vulkan с выровненной сортировкой `ListOrders` и запасным путём для старых GPU, WebGPU и WebGL 2 (`ZENGINE_BINDLESS=0` для A/B). На `Mats300` `CPU.Opaque` 0,594 → 0,091 мс (−84,8 %), `GPU.Opaque` 0,321 → 0,145 мс (−52,8 %); на `SnowLevel` (200 лайтмап-объектов) `CPU.Opaque` −45,9 % (D3D12) / −54,6 % (Vulkan); подробности в [bench-log/2026-12.md](bench-log/2026-12.md). Count buffer на GPU и WebGL `WEBGL_multi_draw` проверены и отклонены.

- Отложено: исследование meshlets / mesh shaders / DGC / Work Graphs. (WebGPU Render Bundles и не-bindless батчинг лайтмап `VSMeshLMInst` реализованы 2026-12-06.)

### G-4. Deferred+ (Clustered Deferred с compute-освещением)

Статус: **выполнено 2026-12-22** (`G-4.0..G-4.6`, кроме опционального R&D `G-4.7`; замеры в [bench-log/2026-12.md](bench-log/2026-12.md)).

- **G-4.7** *(опц., R&D).* Visibility Buffer для листвы и плотных мелких мешей (принимать при выигрыше ≥ 15 % по `GPU.Opaque`).

### G-5. 3D Real-time GI: DDGI + DXR 1.1 `RayQuery` + прокси-BVH

Статус: **выполнено 2026-12-22** (`G-5.0..G-5.5`, кроме опционального R&D `G-5.6`; `GPU.Probes` на `ConiferousForest` 720p: `1,31 → 0,228 мс`, пик `3,76 → 0,620 мс`).

- **G-5.6** *(опц., RTX High).* Режим ReSTIR GI поверх `RayQuery` вместо `SSRTGI`.

### G-6. 2D Radiance Cascades для `lights2d`

Статус: **выполнено 2026-12-22** (`G-6.1..G-6.3`, GPU-тест на 128 источниках света, компиляция DXIL + SPIR-V, откат на WebGL 2 без compute).

## Скриптинг C# и мост FFI

### S-4. Компиляция скриптов, загрузка домена и hot reload

Статус: открыто.

- **S-4.1.** Ускорить `ScriptCompiler` и `BurstCompilation` (`Scripting/ScriptCompiler.cs`, стр. 195–305; `Burst/BurstCompilation.cs`, стр. 38–129): не читать каждый `.cs` дважды (`UnitHash` + `ReadAllText`) и `Assemblies.json` дважды, кэшировать `MetadataReference`, распараллелить парсинг и независимые `.asmdef`; в `BurstCompilation.Process` не вызывать `t.ToString()` для всех деревьев и не пересобирать `Compilation` в цикле на каждое дерево.
- **S-4.2.** Ускорить загрузку домена и hot reload (`Scripting/ScriptHost.cs`, стр. 291–392, 1011–1032, 1371–1387; `Scripting/Lifecycle.cs`, стр. 410–538; `system.rs`, стр. 756–808, 848–969, 1311–1374; `Entities/World.cs`, стр. 293–334): убрать блокирующий `GC.Collect()` в `Unload()`, не держать копии DLL в `s_images` в плеере, объединить 10+ проходов `Assembly.GetTypes()` и 5 отдельных `runtimeInit` в один проход рефлексии при загрузке; батчить сохранение/восстановление полей при hot reload (и обновлять `sc.message_mask`).

## Симуляция: физика, анимация, ткань, навигация и тайлмапы

### F-1. Физика 3D и 2D (`zengine-physics`)

Статус: открыто.

- **F-1.1.** Переработать синк, события и многопоточность 2D-физики (`zengine-physics/src/world2d.rs`, `Impl::signature`/`sync`/`collect_events`/`sync_joints`/`step`, стр. 100–136, 216–224, 344–350, 541–566, 720–817, 1072–1170, 1305–1324; `Cargo.toml:15-16`): заменить по-шаговое `Debug`-форматирование `write!(h, "{x:?}")` и безусловный `pose_of` на dirty/version-трекинг; заменить `BTreeMap` scratch в `collect_events` на `HashMap` (сейчас `BTreeMap::clear()` переаллоцирует все узлы каждый шаг) и не слать `CollisionStay`/`TriggerStay` через FFI для покоящихся пар без подписчиков; включить `"parallel"` в `rapier2d`, пропускать сброс сил при их отсутствии, убрать аллокации `Vec` внутри `Hooks::modify_solver_contacts` и заменить O(V³) `triangulate`.
- **F-1.2.** Ускорить 3D-физику (`zengine-physics/src/world3d.rs`, `sync_bodies`/`collider_shape`/`remove_body`/`step`/`cast_all`/`overlap`/`move_character`, стр. 111–125, 305–350, 402–529, 807–908, 1170–1284, 1402–1627): отвязать `sync_bodies` от глобальной `scene.active_version()` (сейчас спавн VFX/UI запускает O(N log N) перепроверку, клонирование `MeshCollider::mesh: String` и сброс `seen_version` у всех тел); добавить кэш `SharedShape` для `TriMesh`/`convex_hull`; пропускать спящие динамические тела в `step()`; убрать единый `Mutex` в параллельном `Collector`; убрать O(K × (P + J)) в `remove_body`, до 1024× повторных `cast_shape` в `cast_all` и аллокации в `move_character`.

### F-2. Анимация и риг персонажей (`zengine-anim`)

Статус: открыто.

- **F-2.1.** Переработать `character::Binding::apply` / `Rig::evaluate` (`zengine-anim/src/character.rs`, стр. 176–221, 320–383, 460–535): кэшировать `ObjectId` костей и морфов и перейти с `BTreeMap<String, ...>` на плотные индексные массивы с параллельным выполнением (сейчас на каждом кадре в один поток аллоцируются и глубоко клонируются 4 `BTreeMap<String>`, некэшированно вызывается `resolve_animation_path` на каждую кость/морф, строятся `6× format!` на IK-цепь и линейно сканируются `joints`).
- **F-2.2.** Оптимизировать `AnimationSystem` и сэмплинг кривых (`zengine-anim/src/system.rs`, стр. 215–383, 422–453, 542–548, 689–711, 858–1010, 1136–1217; `clip.rs`, стр. 33–107; `controller.rs`, стр. 358–436; `animated.rs`, стр. 343–463): отвязать кэш `ClipBinds` от глобальной `scene.structure_version()`, убрать аллокацию 2 `String` в `channel_of` при попадании в кэш, по-кадровую проверку имён костей в `prepare`, жёсткий сброс кэша при >16 384 записях в `Evaluator::trim` и пересоздание `Evaluator` в `sample()`; вынести `write_index` из `Evaluator::write` в `PoseScratch` и не клонировать `rt.rest` и `l.mask` в `AnimationSystem::update`; предрассчитывать `auto_tangent`, кэшировать курсор ключа и паковать TRS-каналы; не пересчитывать/не сортировать `blend_weights` до 3× за кадр и заменить строковый поиск состояний/параметров и `describe()`-отражение для non-transform/blendShape треков на индексы.

### F-3. Симуляция ткани (`zengine-cloth`)

Статус: открыто.

- **F-3.1.** Распараллелить `prepare`/`finish` и связанные слои, убрать по-кадровый JSON и дубли расчётов (`zengine-cloth/src/mesh.rs`, `MeshRig::write`/`is_valid`, стр. 870–882, 939–1063; `system.rs`, стр. 164–196, 580–682, 780–1004): распараллелить `prepare()`, `MeshRig::write` и независимые части `advance_cluster`; убрать повторный 4×4 `skin.inverse()` при `reduction > SEAM`; кэшировать `bone_objects` вместо по-кадрового парсинга JSON `r.bones` и глубокого `serde_json::Value` сравнения в `is_valid`; не клонировать весь компонент `Cloth` (включая `paint_mask`) и переиспользовать scratch-буферы подшагов (вынос деформации вершин меша на GPU — в `G-14.2`).
- **F-3.2.** Ускорить коллизии и солвер (`zengine-cloth/src/solver.rs`, стр. 265–278, 333–402, 450–463, 521–596, 658–701; `contact.rs`, стр. 220–288, 507–744; `grid.rs`, стр. 56–101): добавить AABB-отсечение ткани/коллайдеров и предрассчитать `radius_curve` до цикла `Particles::collisions` (сейчас O(C × (E + V)) дважды на подшаг); предрассчитать длины рёбер и `inverse_mass` в `distances`, убрать повторный расчёт рёбер/нормалей в `unfold` и `powf` в `integrate`; ускорить `Contacts::find`, `Grid::build` (сейчас 3 прохода), CCD-бисекцию и кэшировать `Neighbours` по ID кластера.

### F-4. Навигация (`zengine-nav`)

Статус: открыто.

- **F-4.1.** Ускорить поиск пути, запросы и динамический carving (`zengine-nav/src/system.rs`, стр. 76–143, 286–571, 628–941; `data.rs`, стр. 14–45): перейти с сырой сетки ячеек на объединённые выпуклые полигоны + funnel (или для текущей сетки: вынести `area_cost` из `BTreeMap::get` в `[f32; 32]` LUT, ввести лимит узлов A*, заменить O(L²) выпрямление на бинарный поиск); добавить спиральный обход с сужением радиуса в `sample_position` (сейчас O(R²)) и единый DDA в `raycast`; ограничить инвалидацию carving затронутой областью вместо массового репаса всех агентов при сдвиге одного препятствия; кэшировать `update_links`, переиспользовать `SpatialGrid2D` и отделить крупные препятствия от размера ячейки толпы.
- **F-4.2.** Ускорить запекание NavMesh (`zengine-nav/src/bake.rs`, стр. 258–287, 418–489, 846–902): мутировать `Vec<Solid>` на месте в `add_solid` вместо переаллокации на каждый фрагмент; отсекать `NavMeshModifierVolume` по AABB; убрать двойной `build_links()`; ограничить BFS эрозии радиусом агента и распараллелить запекание.

### F-5. Тайлмапы (`zengine-tilemap`)

Статус: открыто.

- **F-5.1.** Кэшировать `.meta`-формы, добавить dirty-чанки и ускорить rule-tiles (`zengine-tilemap/src/collider.rs`, `custom_tile_shapes`/`build_polygons_for_tilemap`/`update_tilemap_colliders`, стр. 41–88, 133–168, 230–281; `resolve.rs`, стр. 52–165; `library.rs`, стр. 38–68): кэшировать `custom_tile_shapes` на `TileAsset` (сейчас синхронное чтение `.meta` и парсинг JSON на каждую клетку, плюс каждый кадр из `lights2d.rs:438`); перевести `resolved_cells` и коллайдеры на dirty-чанки вместо пересборки всей карты и инвалидации от глобального `db.version()` (заменить `HashMap` на `FastMap`); вычислять 8-битную маску соседей один раз на клетку в rule-tiles; убрать глобальный `LIBRARY` mutex и `stat`-вызовы `asset_file_stamp` каждые 500 мс в Play-режиме.

## Ассеты, звук, UI и редактор

### U-1. Ассеты и пикинг (`zengine-assets`)

Статус: открыто.

- **U-1.1.** Фоновая загрузка, LRU-кэш и ускорение импорта (`zengine-assets/src/database.rs`, стр. 90–107, 345–595, 727–753, 838–1023, 1534–1552; `import.rs`, стр. 185–208, 301–330, 529–585, 1011–1140; `types.rs`, стр. 168–258; `prefab.rs`, стр. 60–479): вынести декодирование и BC-сжатие при промахе `load_texture`/`load_obj` с главного потока; ввести LRU/вытеснение в RAM-кэшах и точечную инвалидацию в `refresh()` вместо полного `invalidate_caches()` при изменении одного любого файла; кэшировать sub-ref спрайтшитов `guid#sub` в `load_texture` и `.meta` в `importer_settings`; заменить `3× powf(1/2.2)` на пиксель в `next_mip` на LUT, 8 проходов `bleed_transparent_rgb` — на BFS от границы, проверять заголовок `.ptex`/`.pmesh` до чтения всего файла; убрать 6 аллокаций векторов на кадр в `Mesh::deformed_vertices` и O(N²) `prefab::refresh_root` + глубокое клонирование `Arc<Json>`.
- **U-1.2.** Ускорить CPU-рейкаст (`zengine-assets/src/picking.rs`, `raycast`, стр. 92–217): убрать клонирование строк мешей до AABB-отсечения и добавить BVH/quadtree по треугольникам мешей и террейна (сейчас линейный перебор до 524K треугольников на каждый hover при скульпте).

### U-2. Звук (`zengine-audio`)

Статус: открыто.

- **U-2.1.** Оптимизировать RT-граф, стриминг и DSP (`zengine-audio/src/graph.rs`, `Voice::mix`/`Graph::render`, стр. 346–374, 471–496; `stream.rs`, стр. 40–46, 202–215; `ring.rs`, стр. 136–148; `dsp.rs`, стр. 119–306): пропускать виртуализированные/немые голоса (`volume == 0`) вместо полного ресэмплинга и микширования; читать из `StreamReader` блоками по 256 фреймов вместо `Ordering::Release` на каждый сэмпл (48k/с на поток) и убрать 5 мс `park_timeout`/последовательное декодирование в одном стриминг-потоке; байпасить тихие группы микшера, добавить быстрый путь `step == 1.0` и SIMD, убрать `% frames` в `Delay` и скалярный `tanhf` в `Distortion`.
- **U-2.2.** Фоновая загрузка, память и Web Audio (`zengine-audio/src/system.rs`, стр. 190–195, 374–442, 701–712, 855–916, 1198–1398; `decode.rs`, стр. 104–114, 375–388; `mixer.rs`, стр. 116–127, 292; `web.rs`, стр. 35, 103–111): реализовать `load_in_background` (сейчас декодирование, ресэмплинг и prefill синхронны на главном потоке); добавить вытеснение `pcm_cache`/`file_cache` и хранение `i16` вместо `Vec<f32>`; убрать по-кадровые аллокации, пере-нормализацию базиса слушателя на каждый голос, 4× `length()`, обход сырого `serde_json::Value` в `custom_rolloff` и сборку `BTreeMap` в `set/get_mixer_value`; заменить устаревший main-thread `ScriptProcessorNode` в вебе на `AudioWorkletNode`.

### U-3. UI (`zengine-ui`: Canvas UI, шрифты и UITK)

Статус: открыто.

- **U-3.1.** Оптимизировать Canvas UI (`zengine-ui/src/canvas.rs`, стр. 322–352, 465–764, 1361–1426, 2208–2451): добавить dirty-трекинг и кэш геометрии/текста (сейчас каждый кадр полный ре-лэйаут, ре-шейпинг и пересборка всех вершин); мемоизировать `measure_axis` (убрать O(2^D) на вложенных layout-группах); убрать `3× powf(2.2)` на глиф в `add_quad`, линейный скан `db.all()` в `resolve_inline_sprite` и добавить AABB-отсечение перед `Affine::invert()` в `pick_internal`.
- **U-3.2.** Оптимизировать атласы шрифтов (`zengine-ui/src/font.rs`, стр. 98, 131–151, 247–387; `uitk/paint.rs`, стр. 133–136): перевести атлас с `RGBA8` на `R8`/`A8` (в 4× меньше RAM/VRAM), перейти на ленивую растеризацию глифов по требованию вместо синхронных 640 глифов на главном потоке, добавить LRU-лимит и квантование `pixel_size` для WorldSpace-текста, убрать `format!` под глобальным мьютексом и кэшировать asset-GUID шрифты в UITK.
- **U-3.3.** Убрать остаточный оверхед UITK (`zengine-ui/src/uidocument.rs`, стр. 316–319, 467; `uitk/uxml.rs`, стр. 99–107, 406–414; `uitk/paint.rs`, стр. 62–92, 818–831; `uitk/panel.rs`, стр. 465–518, 858, 936–941, 1017–1033, 1426–1465; `uitk/element.rs`, стр. 407–413, 566–577, 962–979, 1150–1152; `uitk/controls.rs`, стр. 166–195): убрать сырые OS `stat` на каждый кадр в `UIDocumentSystem::ensure` и лишнее копирование `UiDrawData`; передавать индексированные треугольники из `DrawList::append_to` и упростить тесселяцию `Painter::shadow`; не клонировать `Vec<Callback>` на каждый `PointerMove` в `dispatch`; батчить `Element::clear` (сейчас O(N × (S + B + G)) в `element_detached`); ограничивать `update_transforms` поддеревом скролла, оптимизировать `poll_bindings`/многоточие и убрать TLS `RefCell<FastMap>` + `Rc`-клон в `node_of` на каждый вызов метода элемента.

### U-4. Редактор (`zengine-editor-ui`, `zengine-editor-core`, `zengine-editor-graphs`, `zengine-editor-scripting`)

Статус: открыто.

- **U-4.1.** Не перерисовывать вьюпорты в простое и оптимизировать оверлеи (`zengine-editor-core/src/panels/scene_view.rs`, стр. 2069, 2121–2143, 2683–2739, 2853–2977): пропускать рендер Scene и Game view в Edit Mode при отсутствии изменений сцены/камеры/ввода; в `build_scene_overlays_with` обходить нужные компоненты вместо всех `scene.objects()` каждый кадр; не запускать CPU-рейкаст террейна на каждый hover без рисования.
- **U-4.2.** Оптимизировать Инспектор, Project Browser и `Form` (`inspector_uitk.rs`, стр. 211–294, 448–479, 763–775, 1058–1082; `project_uitk.rs`, стр. 175–182, 511–649; `zengine-editor-ui/src/form.rs`, стр. 623–1090): кэшировать `target_props` по версии компонента вместо по-кадровой JSON-сериализации и убрать принудительный `request_repaint()` 10 Гц из `schedule` (`panel.rs:858`); виртуализировать сетку тайлов Project Browser, убрать синхронную загрузку материалов/текстур при открытии папки и O(folders × assets) в `folder_children`; в `Form` не вызывать `refresh_items()`/`f.refresh()` и клонирование списков при неизменных данных.
- **U-4.3.** Оптимизировать UI-рендер редактора, фоновый I/O и панели (`zengine-editor-ui/src/canvas_uitk.rs`, стр. 65, 390–625; `host.rs`, стр. 355–779; `gui.rs`, стр. 1036–1464; `zengine-editor-core/src/app.rs`, стр. 1891–2065, 2559–2561; `edit.rs`, стр. 88–96, 290–340, 948–960; `tasks.rs`, стр. 41–81; `console_uitk.rs`, `hierarchy_uitk.rs`, `shell.rs`, `dock.rs`): заменить `Box<dyn Fn>` в `Canvas` на плоский enum команд и кэшировать `layout_text`; убрать двойное копирование и де-индексацию `UiDrawData` между `UiHost`, `Win` и `gui::draw_data()`; вынести 30-секундный JSON-бэкап сцены и 10-секундный `db.refresh()` с главного потока (и не делать полный рескан при активном `DirectoryWatcher`); убрать по-кадровый CoreCLR JSON-опрос `progressList` при отсутствии задач, а также лишние по-кадровые пересборки/аллокации в Console (`Collapse` + `dropped > 0`), Hierarchy (`hovered_row` в `rows_sig`), Shell, Dock, `toolkit_window`, `track_selection_history` и `update_particle_preview`.
- **U-4.4.** Починить VSync, фрейм-пейсинг и замеры памяти в главном цикле редактора (`zengine-editor-core/src/app.rs`, `main_loop`/`pace_frame`/`is_idle`, стр. 40–43, 1628–1667, 2228–2269): `vsync` сейчас привязан к `self.auto.active` (выключен во всех интерактивных сессиях); Start Screen (`!has_project`), Play Mode (`!editing()`) и активный Edit Mode крутятся без лимита FPS и игнорируют `target_frame_rate`; `gpu_memory_mb()`/`process_memory_mb()` вызываются каждый кадр даже при закрытом окне Profiler.
- **U-4.5.** Оптимизировать окна графов редактора (`zengine-editor-graphs`: `shader_graph_window.rs`, стр. 66–178, 402–496, 636–939, 1599–2059; `zengine-render/src/shadergraph.rs`, стр. 32–40, 631–743; `animation_editor.rs`, стр. 570–665, 741–995, 1281–1311, 1504–1911; `timeline_window.rs`, стр. 239–292, 448; `timeline_uitk.rs`, стр. 126–532; `vfx_graph_window.rs`, стр. 153–238, 699–713): в ShaderGraph кэшировать `.shadersubgraph` (сейчас чтение с диска и парсинг JSON 2–3× за кадр), убрать O(E×N)/O(N×P×E)/O(G×N×|group|) обходы, не рендерить 3D-превью без изменений, обновлять юниформы/дебаунсить перетаскивание вместо синхронной перекомпиляции HLSL каждый кадр, убрать `db.all()` и клон HLSL; в Animation Editor при включённом Preview (на паузе) не клонировать `AnimationClip` и не пересэмплить сцену каждый кадр, починить `animation_preview_playing()` (блокирует idle), убрать по-кадровые обходы `set_focusable`/`db.all()`/двойную линейку и O(T×S) в графе Animator; в Timeline убрать двойное по-кадровое клонирование `tracks` JSON и снимок всей сцены при превью; в VFX Graph не пересобирать весь UI на правке Spawn Rate, убрать клоны в `binding_field` и ограничить JSON-undo.
- **U-4.6.** Оптимизировать расширения редактора на C# (`zengine-editor-scripting`: `script_fields.rs`, стр. 541, 704, 1230–1237, 1374–1532; `editor_scripting.rs`, стр. 276–288, 672, 1338–1393, 1582–1628): в `script_fields` не клонировать JSON списков/структур 3× за кадр для свёрнутых узлов и не клонировать списки `ScriptableObject` в `asset_field` для не-Scriptable полей; в `editor.model.session.step` не клонировать `doc.history` на каждый шаг (`mem::take`); кэшировать `[CanEditMultipleObjects]` и снизить JSON FFI в `draw_managed_inspector` и `update_script_gizmos`; убрать O(S² × depth) в `mirror_selection`.

## Сборка, пакеты, веб-шейдеры, BasisU, Remote и CLI

### I-2. Пайплайн сборки, `.pak` и веб-шейдеры (`zengine-editor-tools`, `zengine-shader-web`)

Статус: открыто.

- **I-2.1.** Ускорить сборку игр и упаковку `.pak` (`zengine-editor-tools/src/build_pipeline.rs`, стр. 87–110, 607–647, 720–830, 874–894, 1257–1317, 1842, 2080–2167, 2290–2349, 2709–3013): в веб-сборке пропускать неиспользуемое BC-сжатие текстур перед повторным декодированием для BasisU; включить инкрементальный `.pak` в `write_web_pak` (`stamp_path`) и убрать копирование через `Library/WebBuild/`; писать `write_pak_incremental` потоково вместо удержания всего сжатого архива в `compressed_map` в RAM; кэшировать `trim_web_assemblies` (`illink` + `webcil` + параллельный deflate вместо однопоточного level 9 и блокирующего `.output()`); распараллелить `.lighting` BC6H, `.zmodel`→GLB, импорт OBJ и `write_tar_gz` (без пережатия уже сжатого `game.pak`); потоково хэшировать `web_build_version` и убрать двойное чтение текстов/glTF в `collect_build_assets`.
- **I-2.2.** Оптимизировать трансляцию веб-шейдеров (`zengine-shader-web/src/wgsl.rs`, стр. 12–26, 43–73; `glsl.rs`, стр. 16–19, 180–201; `locals.rs`, стр. 97, 224, 269–297, 485–493): убрать безусловную повторную полную валидацию Naga в `wgsl::translate` при неизменённых глобальных переменных; кормить `naga::front::spv::Frontend::new` напрямую из `placed.words` без копии в `Vec<u8>`; убрать клонирование `Expression`/`Statement` при read-only обходе в `locals.rs` (`HashMap` → плотный `Vec`) и ранние аллокации в `parallel_phi_stores`.

### I-3. Менеджер пакетов и VCS (`zengine-project`)

Статус: открыто.

- **I-3.1.** Оптимизировать разрешение пакетов и вызовы `git` (`zengine-project/src/packages.rs`, `available`/`versions_of`/`fetch_git`/`resolve`, стр. 530–616, 781–786, 865–950; `vcs.rs`, `with_meta_files`/`run_process`/`status`/`commit`/`lock`, стр. 135–217, 306–370, 460–468): не вызывать принудительный `available(true)` (синхронные HTTP и обходы папок) в `resolve()` без реестровых зависимостей, распараллелить скачивание/клонирование и не клонировать `Vec<RegistryPackage>`; в `fetch_git` делать `fs::rename` после удаления `.git` вместо рекурсивного `copy_tree`; объединить 3–4 последовательных вызова `git` в `status`/`commit`, убрать поллинг `try_wait` (`sleep(1..20ms)`) и O(N²) `with_meta_files`.

### I-4. Remote RPC и CLI (`zengine-remote`, `zengine-cli`)

Статус: открыто.

- **I-4.1.** Оптимизировать транспорт и горячие операции RPC/CLI (`zengine-remote/src/http.rs`, стр. 65–128; `server.rs`, стр. 118–238, 717–974; `protocol.rs`, стр. 31–123; `ops/workspace.rs`, стр. 88–133, 471–485; `ops/scene.rs`, стр. 318–371, 436–477, 582–613, 751–800; `ops/model.rs`, стр. 44–49; `ops/asset.rs`, стр. 197–295, 1006–1014; `logs.rs`, стр. 32–60; `zengine-cli/src/cmd/project.rs`, стр. 176–196; `live.rs`, стр. 197–592; `shader.rs`, стр. 190–222): добавить HTTP keep-alive и пул потоков вместо нового TCP + OS-потока на запрос, убрать двойное клонирование JSON, раздельный `write_all` и по-кадровое формирование `set_status` JSON при отсутствии опроса; убрать O(N²) `object_path` в `scene.tree`/`object.find` и O(N²) `Vec::contains` в `validate_file`/`validate`/`references`/`export_package`; убрать двойной обход `Assets/` в `Workspace::open` и чтение всех `.cs` в `find_script_class`; конвертировать `ModelDocument → ModelData` напрямую вместо round-trip через `export_glb_bytes` + `load_gltf_bytes`; фильтровать логи до сборки JSON и кэшировать `rpc.discover`; перевести `shader::run_jobs` с фиксированных 8 чанков на динамическое распределение по числу ядер.

### I-5. Скорость тестов и лишние пересборки Cargo

Статус: открыто.

- **I-5.1.** Убрать каскадную пересборку редактора, CLI и плеера на каждый коммит (`rust/build-support/exe_info.rs`, `emit_build_id`/`embed`/`head_commit`, стр. 41–103; `zengine-build`, `zengine-editor-core/Cargo.toml:12`, `zengine-editor-tools/Cargo.toml:22`): `embed()` уже не следит за `.git/HEAD` в `debug`-сборке без `ZENGINE_BUILD_DIRTY=1`, а `emit_build_id()` в `zengine-build` всегда подписывает Cargo на `.git/HEAD`, `logs/HEAD`, `packed-refs` и текущую ветку. От `zengine-build` зависят `zengine-editor-core` (его тянут `zengine-editor-graphs`, `zengine-editor-scripting`, `zengine-editor-tools`, `zengine-editor`), `zengine-cli` и `zengine-player` — любой коммит, pull или rebase пересобирает весь стек. Отключить слежение за `HEAD` в `debug` и/или вынести `zengine-build` из библиотечных крейтов редактора, передавая build id из бинарников.
- **I-5.2.** Устранить перекомпиляцию графа из-за унификации фич и `build.rs` (`zengine-assets/Cargo.toml:10`, `zengine-anim/Cargo.toml:10`, `zengine-model/Cargo.toml:19-20`, `zengine-remote/Cargo.toml:10-11`, `zengine-player/Cargo.toml:19`, `zengine-render/Cargo.toml:53`, `zengine-basisu/build.rs`, `zengine-basisu-encode/build.rs`, `zengine-render/build.rs:51`): фича `recipe-schema` (`dep:schemars`) на `zengine-assets` и `zengine-anim` включается только через `zengine-model`, из-за чего `cargo nextest run --workspace` / редактор / CLI и `cargo test -p <крейт>` / `zengine-player` (`default-features = false` на `zengine-remote`, без `modeling` и `zengine-model/gpu-profile`) собирают `zengine-assets` и всех его потребителей с разными хэшами фич. Также `ZENGINE_BUILD_DIRTY` в `exe_info.rs` (стр. 42, 55) инвалидирует `build.rs` при переключении между обычной и dist-сборкой; `rerun-if-changed` указывает на директории (`cpp`, `basis_universal/transcoder`, `../zengine-basisu/basis_universal/encoder`, `shaders/fsr3`), где любое изменение mtime папки перезапускает сборку (в `basisu*` — C++ с `opt-level(3)`); в `zengine-render/Cargo.toml` в `dev-dependencies` дублируется `bytemuck = "1"`. При диагностике конкретного промаха использовать `CARGO_LOG=cargo::core::compiler::fingerprint=info`.
- **I-5.3.** Оптимизировать расписание и монолитные бинарники в `cargo nextest` (`rust/.config/nextest.toml`; `zengine-engine/tests/bridge_assemblies.rs`; `zengine-script/tests/runtime.rs`; `zengine-engine/tests/bench_micro.rs`; `zengine-render/tests/it/auto_lighting.rs`; `zengine-cli/tests/it/live.rs`; `zengine-model/tests/it/`): снять актуальный профиль медленных тестов (после замера 2026-11-23 на 45–71 с выросло число тестов: `zengine-render` — 252, `zengine-model` — 220); задать `priority` последовательным группам `auto-lighting` (`max-threads = 1`, 11 тестов) и `live-editor` (`max-threads = 1`, live-тесты в `live.rs`, плюс проверить возможность `max-threads > 1` или переиспользования процесса редактора); добавить в `priority` тяжёлые модули `zengine-model`; вынести `bench_micro` (CoreCLR-микробенчмарк, проверяющий только значения > 0) из дефолтного прогона `nextest` в отдельный профиль или `#[ignore]`; разбить оставшиеся монолитные одиночные `#[test]` на параллельные бинарники по аналогии с `bridge_*` (`bridge_assemblies::assemblies_in_the_engine` — 11 шагов, `runtime::managed_runtime_end_to_end` — 7 секций).
- **I-5.4.** Ускорить тяжёлые прогоны тестов и `scripts/check.ps1` (`rust/crates/zengine-model/Cargo.toml`, `M-112`, `G-17.3`; `rust/crates/zengine-render/src/dxc.rs`, `run_with_timeout`, стр. 331–345; `scripts/check.ps1`; `tools/nextest/managed.py`): для CPU-тестов `zengine-model` (сейчас `opt-level = 1` в `dev`) рассмотреть отдельный тестовый профиль с `opt-level = 2/3` помимо оптимизации самого крейта (`M-112`); в `dxc.rs` убрать поллинг `thread::sleep(2ms)` и двойную компиляцию при `$Globals` (`G-17.3`) для холодных прогонов после правок общих `.hlsl`; в `scripts/check.ps1` запускать `dotnet test` (и переиспользовать готовый `ZENGINE_MANAGED_DIR` в `managed.py`) параллельно с `clippy` вместо строго последовательной цепочки `fmt → clippy → dotnet test → nextest`.

## Моделирование для агентов

Статус: открыто. Реализованные [сценарии M-1–M-30](MODELING-WORKFLOWS.md), [проверка моделей, история и схема](MODELING-REVIEW.md), [параметрические сборки](MODELING-ASSEMBLIES.md), [подгонка по референсам](MODELING-REFERENCES.md) и [команды студии](MODELING-STUDIO.md) описаны отдельно; полный план развития вынесен в [дорожную карту моделирования](MODELING-ROADMAP.md), детали покраски и кистей — в [план текстурирования](MODELING-TEXTURING-PLAN.md).

- **M-37, M-40–M-43. Подгонка по референсам.** Сделано, в `main` (`f489c3f`): `model calibrate`, `model fit`, `symmetrize`, исправление обрезки ответов C# после 1023 байт и [пример](MODELING-REFERENCES.md).
- **M-44–M-48. Операции с сеткой.** Сделано, в `main` (`f489c3f`): `knife`, `grid`, `slide`, `lattice`, `mesh_deform` и `loft` подключены в рецептах, схеме, сборках и тестах `topology::`.
- **M-51. Локальная детализация скульптур.** Сделано: локальное подразделение Catmull–Clark (`modifiers::catmull_clark_local`) со сшивкой границы без T-стыков и разрывов, поле `region` (`FaceQuery`) в `multires` (до 8 уровней с оценкой бюджета по выбранному участку и экономным `edit_level` без клонирования `BMesh`), тесты `detail::`.
- **M-52. Автоматическая квад-ретопология.** Сделано (`01cedfe`): модуль `quad_remesh.rs` и операция `quad_remesh` (4-RoSy поле по оператору формы с ограничениями по острым рёбрам и направляющим кривым/ломаным, тангенциальная релаксация, проекция через `TriBvh`, привязка острых рёбер и углов, тесты `quad_remesh::`).
- **M-53. Кривые Безье.** Сделано (`411f005`): примитив `Curve`/`Spline`/`BezierPoint` в `.zmodel`, де Кастельжо `split`, адаптивное `flatten`, `length`, `closest_param`, `recalc_handles`, операции `curve`, `curve_edit` (включая плоский `offset`) и `curve_to_mesh` на RMF-кадрах `sweep.rs`, тесты `curves::`.
- **M-62. Стек материалов.** Сделано (`68ba707`): модуль `material_stack.rs`, хранение редактируемых слоёв (`Fill`, `Paint`, `Group`, `Filter`, `LayerMask`) в `ModelMaterial::layers` внутри `.zmodel`, операция `material_layer` (`add`, `remove`, `reorder`, `set`, `duplicate`, `paint`, `mask_paint`, `rebake`), сравнение до/после `compare_layer` по всем каналам, интеграция с историей, тесты `material_stack::`.
- **M-102. Линии и узоры.** Сделано (`10d10a8`): модуль `paint_path.rs` и операция `paint_path` (источники `curve`, `polyline`, `edges`, `seams`, `edge_tag`, `face_border`, параллельные смещения `offsets`), режимы `chain` (равномерный шаг без дублирования начала на замкнутом контуре), `ribbon` и `stretch` в `paint/placement.rs`, тесты `paint_tools::`.
- **M-103. Материальные кисти.** Сделано (`c8a768f`): поканальные настройки `channel_opts` (сила, инверсия, смешивание, блокировка, своя альфа-маска), поворот касательных нормалей с углом отпечатка, генерация нормалей из высоты `height_to_normal_scale` (Собель) и раздельное редактирование прозрачности `alpha_value` в `pbr_paint`, тесты `paint_tools::`.
- **M-104. Маски и заливка.** Сделано (`58fca9b`): селекторы `MaskSelector` (`color` с опциональной заливкой `contiguous_seed`, `connected` для изоляции соприкасающихся оболочек, `faces`, `material`, `uv_island`, `stencil`), режимы кисти маски `MaskMode` (`add`/`subtract`/`restore`/`replace`) и морфология/растушёвка (`expand_px`/`shrink_px`/`feather_px`) в `material_stack.rs`, тесты `material_stack::`.
- **M-105. Ретушь.** Сделано (`bc35936`): инструменты `erase` (включая `LayerStroke::erase`), `restore`, `dodge`, `burn`, `hue_sat`, `heal` (подгонка тона по локальному среднему) и переключатель `clone_aligned` (фиксированный / смещаемый источник) в `paint.rs`/`composite.rs`/`material_stack.rs`, тесты `paint_tools::`.
- **M-106. Бесшовная покраска в 3D и UV.** Сделано: единый режим `PaintSpace` (`surface`/`uv`) в `Paint` и `PbrPaint`, радиальная симметрия `RadialSymmetry` в `stroke.rs`, автоматическая диагностика UV-атласа `paint::diagnose_uv_paint` (швы, растяжение, перекрытия/зеркальные острова с предупреждением, поля под mip-уровни), тесты `paint_tools::`.
- **M-108. Скорость покраски и частичный пересчёт.** Сделано (`a34086c`): 3D-AABB отсечение треугольников и `WorkBuf::Sparse` в `paint.rs`/`composite.rs`, частичная дилатация `dilate_image_subregion`, общая растеризация и `PaintBatch` для `PbrPaint` и истории (`execute_paint_batch`, быстрый `redo`, `edit_paint_revision`), отчёт `dirty_rect`, замеры 1К/2К/4К в [bench-log/2026-12.md](bench-log/2026-12.md).
- **M-111. Универсальная упаковка игрового ассета (`model pack`).** Сделано: модуль `pack.rs`, шаг `pack_asset`, RPC `model.pack` и команда CLI `zengine model pack` (сборка многодетальной модели в бюджет `max_draw_calls`/`max_atlases`, контроль `texels_per_meter`, авто-развёртка, запекание AO, генерация LOD), тесты `game_ready::`.
- **M-110. Живая связка `.zmodel` ↔ сцена редактора.** Сделано: `sync_model_instances` и `check_for_model_changes` в `zengine-anim/src/model.rs` (перестройка дочерней иерархии модели при сохранении `Transform` и пользовательских дочерних объектов корня), автообновление сцены редактора по file watcher и после live RPC `model.*` (`zengine-editor-core`), инспектор `.zmodel` с кешируемой сводкой частей/материалов/слоёв/скелета/рецепта, drag-and-drop в сцену и кнопками **Reload & Sync Scene** / **Export GLB** (без отдельного GUI-редактора моделирования). Все задачи P1 из [дорожной карты](MODELING-ROADMAP.md) выполнены.
- **P2 (M-54–M-69, M-84, M-89–M-96, M-107).** Выполнено полностью: процедурное моделирование (`fields.rs`, `geo_graph.rs`, `scatter.rs`, `panelize.rs`, `arch.rs`, `foliage.rs`, `routing.rs`, `damage.rs`), материалы/проекции/UV/библиотека (`proc_tex.rs`, `smart_material.rs`, `projection.rs`, `trim_sheet.rs`, `uv_ops.rs`, `photo_normal.rs`, `library.rs`, `brush_builder.rs`) и подготовка игровых ассетов (`optimize.rs` + `zengine model optimize`, `colliders.rs`, `sockets.rs`, `prefab_export.rs`, `impostor.rs`). Подробности в [дорожной карте](MODELING-ROADMAP.md).
- **M-112. Производительность `zengine-model`** *(открыто)*:
  - **M-112.1.** Многопоточность, `TriBvh` и запекание (`zengine-model/Cargo.toml`; `bake.rs`, стр. 140–356, 551–605; `bmesh_bvh.rs`, стр. 9–25, 227–260, 425–469): подключить многопоточность по крейту (сейчас всё строго на 1 ядре); выделить компактные 36-байтные позиции в `TriBvh` вместо 188-байтного `BvhTri`, добавить child-AABB / near-first в `raycast_any` и SAH; в `bake.rs` проверять `filled[idx]` до TBN-ортогонализации, использовать `closest_point_within` в `compute_local_curvature` и двойную буферизацию + BFS-фронтир в `dilate_image` вместо клона `RgbImage` на каждый проход.
  - **M-112.2.** Ремешинг, скульптинг, UV, подразделение, boolean и LOD (`remesh.rs`, стр. 62–225; `quad_remesh.rs`, стр. 162–774; `sculpt.rs`, стр. 444–799; `uv.rs`, стр. 274–286, 506–660; `modifiers.rs`, стр. 102–369; `boolean.rs`, стр. 57–121, 342–350; `lod.rs`, стр. 226–753): узкополосный SDF / octree и плоская индексация в `voxel_remesh` (вместо плотного `O(N³)` × 2 безлимитных BVH); убрать O(V×S)/O(V×G)/O(C×V) сканы, повторный `bvh.closest_point` и двойную сборку `TriBvh` в `quad_remesh`; добавить пространственный индекс в `sculpt` вместо скана всех вершин и `Vec<VertId>` на каждый мазок; заменить `Vec<BTreeMap>` на CSR в PCG для `solve_lscm_island` и пересчитывать только складчатый остров; заменить 13 `FastMap` и пер-грань `BTreeMap` на плотные массивы в `subdivide_catmull_clark`; добавить AABB early-out в `boolean::robust_inside` и убрать линейные сканы тегов / пер-поп аллокации в `boolean` и `lod::decimate`.
  - **M-112.3.** Покраска поверх `M-108`, стек материалов, экспорт GLB и упаковка (`paint.rs`, стр. 555–688, 884–902, 1429–1482, 1714–1735; `paint/composite.rs`, стр. 193, 305–312; `material_stack.rs`, стр. 808, 1043–1064, 1221, 1427, 1473–1579; `glb.rs`, стр. 71–181, 527, 620–633; `import.rs`, стр. 26–43, 298–335; `pack.rs`, `optimize.rs`, `atlas.rs`): убрать полные клоны и проходы по 4K-текстурам для локальных мазков `Roughness`/`Metallic`/`alpha_value`/`Blur`/`Sharpen`/`Heal`, вычислять `vert_normal` после 3D-AABB отсечения в `rasterize_samples` и оптимизировать `diagnose_uv_paint` (~285M обращений в `FastMap`); добавить кэш слоёв и dirty-rect в `material_stack::render_stack_maps` и двойную буферизацию в `morph_mask_grid`; использовать glTF `sparse` accessors для морф-дельт, убрать 3× копии буфера в `glb.rs` и лишние расчёты в `Hierarchy::clips`; сократить повторные клоны `ModelDocument`/`BMesh` и лишнее декодирование PNG в `pack`/`optimize`/`atlas`.

## Огромные миры

Статус: закрыто (основные задачи W-1–W-5 выполнены и в `main`). Оставшиеся хвосты:

- `alpha_to_coverage` проведён через `rhi`/`program`/D3D12/Vulkan и включается на `blend_mode == 1 && samples > 1`, но `RenderTarget` пока всегда создаётся с 1 сэмплом (без MSAA).
- `zengine-model` экспортирует `ZENGINE_impostors` (`cross_card` / `octahedral`), а `InstanceBatch` и `CSInstanceCull` маршрутизируют инстансы по бакетам LOD/импосторов; видозависимый выбор кадра/UV для октаэдрических импосторов остаётся задачей материала/шейдера.
- На `InstanceBatch` с несколькими LOD GPU-отсечение идёт напрямую через `CSInstanceCull` в обход одноуровневого Hi-Z пути `CSOcclusionBatch*`.
- Живой бенчмарк леса 1×1 км (`ConiferousForest`) после W-1–W-5 ещё не перемерялся.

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
