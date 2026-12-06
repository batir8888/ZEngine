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
| Rapier | отложено | Остаётся; вернуться, если физика станет узким местом на больших островах тел |
| Модель пользователя Unity | открыто | Рекомендация — оставить GameObject/Component/Inspector/префабы/MonoBehaviour, не копируя внутренности |
| Entities, Jobs, Burst, Collections (~13,7 тыс. строк C#) | решено: развивать | Частичные обновления отрисовки сделаны (A-6); перенос данных в Rust — только по согласованному плану |

## Архитектура

### A-2. Мост C# ↔ движок по строкам

Статус: открыто. На прямые функции `NativeApi` переведены Transform, 3D/2D физика (`Rb*`, `Rb2d*`, `Phys2dQuery`), навигация (`NavAgentState`, `NavQuery`, `NavAgentOp`, `NavArea`), аудиомикшер и громкость (`AudioMixer`), частые геттеры времени и статуса (`TimeExtra`, `AppFlags`) и параметры аниматора (`AnimParam`).

- Осталось ~636 вызовов `Native.Get*/Set*` по имени свойства (`bridge/objects.rs`, 0,27–0,47 мкс) и 188 вызовов `Native.Service*` с текстом/JSON (`bridge/services.rs`, 2–3 мкс — в основном редактор, UI Toolkit, тайлмапы, редкие настройки и ассеты).
- Дальше: переводить оставшиеся сервисы и числовые индексы свойств только если профилировщик игр покажет упор в них.

### A-6. Два мира объектов

Статус: решено (развивать). Частичные обновления матриц (`move_instances` по чанкам 256 экземпляров в `EntitiesGraphicsSystem` → `Scene::move_instances` → `draw_list::List::update_tail`) ускорили `Entities100kFew` (1 % движущихся) с 16,6 → 13,9 мс (`CPU.Items.Tail` ~0,08–0,10 мс), а параллельный расчёт чанков (`draw_list::chunk_instances` и `move_tail` на `JobSystem`, 2026-12-03) ускорил `Entities100kAll` с 16,8 → 14,2 мс.

- Осталось: дальнейшее ускорение загрузки 100 тыс. движущихся экземпляров (расчёт нормалей/границ на GPU); перенос данных сущностей в Rust — только по согласованному плану.

## Графика

### G-3. Multi-draw indirect и подготовка батчей на GPU

Статус: отложено (десктопный MDI + bindless завершён 2026-12-03). Сделаны: общий пул мешей и пул лайтмап-мешей (`mesh_pool.rs`), MDI для простых и bindless cutout-кастеров теней (`shadow_pass`), SIMD-подписи кастеров (`CasterKeys`), bindless-текстуры и таблица материалов (`t34`) для обычных (`PooledRuns`) и лайтмап-объектов (`PooledLmRuns`, `VSMeshLMInst`) на D3D12 и Vulkan с выровненной сортировкой `ListOrders` и запасным путём для старых GPU, WebGPU и WebGL 2 (`ZENGINE_BINDLESS=0` для A/B). На `Mats300` `CPU.Opaque` 0,594 → 0,091 мс (−84,8 %), `GPU.Opaque` 0,321 → 0,145 мс (−52,8 %); на `SnowLevel` (200 лайтмап-объектов) `CPU.Opaque` −45,9 % (D3D12) / −54,6 % (Vulkan); подробности в [bench-log/2026-12.md](bench-log/2026-12.md). Count buffer на GPU и WebGL `WEBGL_multi_draw` проверены и отклонены.

- Отложено: исследование meshlets / mesh shaders / DGC / Work Graphs. (WebGPU Render Bundles и не-bindless батчинг лайтмап `VSMeshLMInst` реализованы 2026-12-06.)

## Сборки

### B-1. Вес сборок

Статус: открыто. Основная оптимизация сделана (упакованные `.lighting`, deflate в `ZENGPAK2`, сжатые `.wasm.z`, BC7/BC5/BC4 на десктопе, ETC1S и UASTC + RDO KTX2 через `zengine-basisu-encode` с уровнями качества Low/Normal/High и RRRG-нормалями, отдельная настройка `webMaxSize` и единый UNIX-штамп `file_time` в кэше импорта; Norilsk `game.pak` 910 → 35 МБ).

- Осталось: ETC2/ASTC не проверены на реальных мобильных устройствах.

### B-3. Обрезка `_framework` в веб-сборках с C#

Статус: открыто. Обрезка неиспользуемых сборок по графу ссылок (`webAssemblies`) сделана (53 из 183 сборок, `_framework` 16,4 → 13,4 МБ).

- Осталось: динамическое отражение по имени (`Type.GetType`, `Assembly.Load`) не отслеживается; обрезка по членам (ILLink) потребует возить IL-сборки и конвертер в webcil.

### B-4. FPS веб-сборок

Статус: открыто. Сделаны: динамическое разрешение (`dynamic_resolution.rs`, включая десктоп D3D12/Vulkan и WebGPU `timestamp-query`), WASM SIMD128 (`zengine-math`, `zengine-basisu`, `ZEngine.Web`), пул `UploadPool` + межкадровые кэши bind groups + прямой present в canvas + `WGPURenderBundle` (`webgpu.rs`, `forward.rs`), `VSMeshLMInst` для WebGPU, оптимизация горячего пути `webgl.rs` (кэш FBO, без лишних аллокаций и клонов `Arc`), `mimalloc`, полноценный Web Mono AOT (`--target web --backend aot`, `PublishTrimmed` + `WasmStripILAfterAOT`), опция `Enable Multithreading` (`web-mt`, COOP/COEP, `jobs.rs`), оптимизация шейдера локального света (`zengine.hlsl`) и `light_clusters.rs`, отключение SSRTGI и 1-tap выборка теней (`ZENGINE_SHADOW_1TAP`) в вебе (замеры в [bench-log/2026-11.md](bench-log/2026-11.md) и [bench-log/2026-12.md](bench-log/2026-12.md)).

- Осталось: сборка `players/web-mt` требует nightly Rust с `rust-src` (`-Z build-std`) и воркслоад `.NET` `wasm-experimental` (`scripts/fetch-dotnet-wasm.ps1 -Threads`); на Intel UHD тяжёлые кадры всё ещё упираются в перекрывающиеся локальные лампы.

### B-6. Кэш веб-сборки между загрузками страницы

Статус: открыто. Cache API по хэшу версии сборки (`{{BUILD_VERSION}}`), быстрый `Halfs::rgb9e5_bytes` и компактный формат рефлексии `.refl` взамен полного листинга DXC в `.dxil` для веб-сборок (`Outputs::WEBGPU` / `Outputs::WEBGL`) сделаны.

- Осталось: ускорение однопоточного транскодирования Basis в вебе (~0,64 с на Norilsk); проверка Firefox/Safari и квот хранилища.

## Долг

- **Векторы движения (FSR 3.1 / TAA):** матрицы, кости, морфы (`blend_shape_weights`) и деформер вершин (`Morphs::of` / Mesh Cloth) пишут векторы движения через `VSSkinMotion`; процедурная деформация в шейдере, смещения вершин пользовательских шейдеров и 2D-спрайты motion vectors не пишут (возможен шлейф).
- **Морфы и деформер вершин (`Morphs::of`):** считаются на CPU (при смене весов/узлов перезаливается весь VB; при отсутствии явных нормалей деформер пересчитывает их поворотом по поверхности; анимации весов из glTF импортируются на `SkinnedMeshRenderer`; `MeshRenderer` без скелета морфов не имеет; `ZEngine.Mesh` пока только для `ScriptedImporter`).
- **Второй UV и Detail maps:** второй UV только у skinned-мешей (`MeshRenderer`/лайтмапы делят слот `uv2`, `TEXCOORD_2+` не импортируются); Detail maps только у встроенного Standard (с `detailMask`, без импорта из glTF).
- **Сглаживание (Auto = SMAA 1x, FXAA, TAA = FSR 3.1 scale 1):** SMAA уровня Medium (без диагоналей и таблиц AreaTex/SearchTex, размывает мелкую контрастную текстуру); своего дешёвого TAA нет; split-screen камеры с неполным viewport имеют раздельную историю в `viewport_rts`, но камеры поверх чужого кадра или в текстуру используют SMAA; сглаживание идёт после каждой камеры; MSAA нет.
- **Сцена:** `Scene::remove_component` и добавление компонента старому объекту — O(n) по колонке типа (`zengine-scene/src/storage.rs`).
- **Хвосты своих бэкендов (D3D12 / Vulkan / WebGPU / WebGL 2):**
  - Vulkan: ~110–130 МБ лишнего RSS драйвера NVIDIA; барьеры после сборки AS не доказываются слоем syncval.
  - WebGL 2: без compute/теней/зондов, линковка освещённой программы 5–7 с.

## Освещение

### L-3. Зонды реального времени на каскадах излучения

Статус: открыто (`renderer/own/radiance_cascades.rs`, `shaders/radiance_cascades.hlsl`, `renderer/rc_scene.rs`).

- Сделано: буферы `CSTrace` сведены к 8 storage-буферам (совместимость с WebGPU — `top` в `nodes`, `sky` в `texels`, `stamps` и `walls` в `light`); бюджет лучей `adapt_ray_budget` динамически масштабируется от `RAYS_PER_FRAME` по таймеру `GPU.Probes`; асинхронная сборка CPU BVH на рабочем потоке при обновлении сцены (`SceneRays::pending`) и пространственное сглаживание между открытыми соседними зондами с учётом стен (`CSTexels`).
- Осталось: нет эталонной сцены для подбора направлений; одиночные яркие пиксели на стыках стен с полом.

### Не подтверждено

- Яркие точки в Hall/Bedroom SnowLevel после запекания и волны на потолке от зондов при `normalBias` 0,5.
