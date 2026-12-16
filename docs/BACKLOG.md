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
| Entities, Jobs, Burst, Collections (~13,7 тыс. строк C#) | решено: развивать | Частичные обновления и GPU-нормали инстансов сделаны (A-6); перенос данных в Rust — только по согласованному плану |

## Архитектура

### A-2. Мост C# ↔ движок по строкам

Статус: открыто. На прямые функции `NativeApi` переведены Transform, 3D/2D физика (`Rb*`, `Rb2d*`, `Phys2dQuery`), навигация (`NavAgentState`, `NavQuery`, `NavAgentOp`, `NavArea`), аудиомикшер и громкость (`AudioMixer`), частые геттеры времени и статуса (`TimeExtra`, `AppFlags`) и параметры аниматора (`AnimParam`). В `engine_call` (`bridge/services.rs`) убраны лишние аллокации `String` (`cstr_cow`), а в `PropAccess` (`bridge/objects.rs` / `Archive::wants_raw`) пропущена сборка временных `Json::Array` в `object_refs`.

- Осталось ~636 вызовов `Native.Get*/Set*` по имени свойства (`bridge/objects.rs`) и 188 вызовов `Native.Service*` с текстом/JSON (`bridge/services.rs` — в основном редактор, UI Toolkit, тайлмапы, редкие настройки и ассеты).
- Дальше: переводить оставшиеся сервисы и числовые индексы свойств только если профилировщик игр покажет упор в них.

### A-6. Два мира объектов

Статус: решено (развивать). Частичные обновления матриц (`move_instances` по чанкам 256 экземпляров в `EntitiesGraphicsSystem` → `Scene::move_instances` → `draw_list::List::update_tail`), параллельный расчёт чанков (`JobSystem`), загрузка сырых 64-байтных мировых матриц с расчётом нормалей на GPU (`CSInstanceCull`, `CSOcclusionBatchEarly`/`Late`) и быстрые консервативные чанковые границы (`chunk_bounds_fast`) сделаны.

- Осталось: перенос данных сущностей в Rust — только по согласованному плану.

## Графика

### G-3. Multi-draw indirect и подготовка батчей на GPU

Статус: отложено (десктопный MDI + bindless завершён 2026-12-03). Сделаны: общий пул мешей и пул лайтмап-мешей (`mesh_pool.rs`), MDI для простых и bindless cutout-кастеров теней (`shadow_pass`), SIMD-подписи кастеров (`CasterKeys`), bindless-текстуры и таблица материалов (`t34`) для обычных (`PooledRuns`) и лайтмап-объектов (`PooledLmRuns`, `VSMeshLMInst`) на D3D12 и Vulkan с выровненной сортировкой `ListOrders` и запасным путём для старых GPU, WebGPU и WebGL 2 (`ZENGINE_BINDLESS=0` для A/B). На `Mats300` `CPU.Opaque` 0,594 → 0,091 мс (−84,8 %), `GPU.Opaque` 0,321 → 0,145 мс (−52,8 %); на `SnowLevel` (200 лайтмап-объектов) `CPU.Opaque` −45,9 % (D3D12) / −54,6 % (Vulkan); подробности в [bench-log/2026-12.md](bench-log/2026-12.md). Count buffer на GPU и WebGL `WEBGL_multi_draw` проверены и отклонены.

- Отложено: исследование meshlets / mesh shaders / DGC / Work Graphs. (WebGPU Render Bundles и не-bindless батчинг лайтмап `VSMeshLMInst` реализованы 2026-12-06.)

## Сборки

### B-1. Вес сборок

Статус: открыто. Основная оптимизация сделана (упакованные `.lighting`, deflate в `ZENGPAK2`, сжатые `.wasm.z`, BC7/BC5/BC4 на десктопе, ETC1S и UASTC + RDO KTX2 через `zengine-basisu-encode` с уровнями качества Low/Normal/High и RRRG-нормалями, отдельная настройка `webMaxSize`, единый UNIX-штамп `file_time` в кэше импорта, `strip = "symbols"` в `[profile.dist]`/`[profile.dist-thin]`, платформенные шейдеры Linux `Outputs::LINUX` без DXIL со SPIR-V + `.refl`, deflate-сжатие кэшей `PTXZ`/`PMSZ`/`ZFLZ`/`PMDZ`, обрезка неиспользуемых ассетов по графу сцен/Resources/StreamingAssets/ProjectSettings без дублирования `model_images` в `Library/Imported`, обрезка неиспользуемых сборок `dotnet/` и `Microsoft.NETCore.App.deps.json` в CoreCLR-билдах, упаковка десктопных сборок Windows/Linux в сжатый `game.pak` (`ZENGPAK2`) с прозрачным VFS-оверлеем в `zengine-core` (`pak.rs`/`files.rs`), потоковым чтением несжатых `.lighting`/аудио, загрузкой `ScriptAssemblies` из пака и инкрементальной перепаковкой, а также бинарный кэш импорта моделей `Library/Imported/<guid>/model.pmdl` с byte-shuffled SoA-геометрией, delta-varint индексами и разреженными морфами, поставляемый через `CacheOnlyAssets` вместо исходников `.gltf`/`.bin`/`.glb`/`.fbx` и модельных картинок; Norilsk `game.pak` 910 → 35 МБ).

- Осталось:
  - ETC2/ASTC не проверены на реальных мобильных устройствах.

### B-3. Обрезка `_framework` в веб-сборках с C#

Статус: открыто. Обрезка неиспользуемых сборок по графу ссылок (`webAssemblies`), статическое сканирование `#US` / `MemberReferences` на `Type.GetType` / `Assembly.Load*` / `Activator.CreateInstance` с предупреждениями сборки и поддержка `Assets/link.xml` сделаны (53 из 183 сборок, `_framework` 16,4 → 13,4 МБ).

- Осталось: обрезка по членам (ILLink) потребует возить IL-сборки и конвертер в webcil.

### B-4. FPS веб-сборок

Статус: открыто. Сделаны: динамическое разрешение (`dynamic_resolution.rs`, включая десктоп D3D12/Vulkan и WebGPU `timestamp-query`), WASM SIMD128 (`zengine-math`, `zengine-basisu`, `ZEngine.Web`), пул `UploadPool` + межкадровые кэши bind groups + прямой present в canvas + `WGPURenderBundle` (`webgpu.rs`, `forward.rs`), `VSMeshLMInst` для WebGPU, оптимизация горячего пути `webgl.rs` (кэш FBO, без лишних аллокаций и клонов `Arc`), `mimalloc`, опция `Enable Multithreading` (`web-mt`, COOP/COEP, `jobs.rs`), точное отсечение ламп по view-space AABB ячейки и конусам прожекторов (`light_clusters.rs`), исключение повторного `dot(N, L)` (`zengine.hlsl`), отключение SSRTGI и 1-tap выборка теней (`ZENGINE_SHADOW_1TAP`) в вебе (замеры в [bench-log/2026-11.md](bench-log/2026-11.md) и [bench-log/2026-12.md](bench-log/2026-12.md)).

- Осталось: перепроверить тяжёлые кадры с перекрывающимися локальными лампами на реальном Intel UHD после улучшений `light_clusters.rs`.

### B-6. Кэш веб-сборки между загрузками страницы

Статус: открыто. Сделаны: Cache API по хэшу версии сборки (`{{BUILD_VERSION}}`) с очисткой старых сборок при старте, обработкой `QuotaExceededError` и ограничением параллелизма декомпрессии `loadPak`; быстрый `Halfs::rgb9e5_bytes`; компактный формат рефлексии `.refl` для веб-сборок; ускорение транскодирования Basis (`NDEBUG`, `BASISD_USE_UNALIGNED_WORD_READS=1` для Wasm32, thread-local `ktx2_transcoder`, быстрый ETC1S → BC7 без chroma filtering, zero-copy чтение KTX2 в `import.rs`).

- Осталось: ручная проверка в Firefox и Safari на реальных устройствах.

## Моделирование для агентов

Команды и примеры перенесены в [руководство студии](MODELING-STUDIO.md) и [сценарии M-1–M-30](MODELING-WORKFLOWS.md). Текущие ограничения хранятся ниже в разделе «Долг».

## Долг

- **Повторение отпечатка при покраске.** В `zengine-model/src/paint/composite.rs` функция `Context::paint` вычисляет координаты `alpha` относительно первой точки пути. На плоской панели из [примера](modeling/brush-tip.json) для `project_paint` с `alpha:"ring"`, `radius:10`, `hardness:1`, кадром 128 и картой 256 одна точка `[28,64,0]` и путь от неё до `[100,64,0]` дали одинаковый PNG и по 670 окрашенных текселей. Четыре отдельных мазка с шагом 24 пикселя дали 2684 текселя. [План M-97](MODELING-TEXTURING-PLAN.md#m-97) предусматривает явный режим повторения с сохранением старого поведения.

- **Почти вырожденная грань после вычитания отверстий.** В [рецепте кронштейна](modeling/bracket.json) замените все три значения `-0.248` на `-0.228`, чтобы сдвинуть левое отверстие вместе с винтом и шайбой на 20 мм. На сетке `Plate`, которую строит `Stack::evaluate` (`zengine-model/src/hardware.rs`), минимальная площадь грани по формуле `BMesh::face_area` уменьшается с 2,62·10⁻¹⁰ до 5,82·10⁻¹¹ м². Это ниже порога 10⁻¹⁰ м² в `check_mesh` (`check.rs`). Исходный рецепт проходит `model build --check`, после сдвига во всех трёх прогонах получена одна ошибка `degenerate_faces`. Она воспроизводится и без обоих шагов `hardware`.

- **Повторная сборка GLB.** `zengine-model/src/import.rs`, `from_asset` восстанавливает редактируемую сетку через `rig::bmesh_from_render_meshes`. В кадре моргания [Juniper](modeling/portrait.json) на 0,25 с исходный `.zmodel` и первый GLB совпали пиксель в пиксель. После `model from-asset` и повторного экспорта средняя абсолютная разница составила 0,30 из 255 на канал, максимум 150 (D3D12, `front` и `persp`, плитка 384). С `--no-quadrangulate` средняя разница составила 0,28. Для дальнейшей правки сохраняйте `.zmodel`.
- **Предупреждение Zig при проверке Linux.** На Windows в `scripts/check.ps1`, шаг `-Linux`, `cargo-zigbuild check` для `x86_64-unknown-linux-gnu.2.28` завершается успешно. При этом `zengine-basisu` и `zengine-basisu-encode` выводят предупреждения Zig о суффиксе `.2.28`. Повторная проверка всего воркспейса с теми же заглушками для `x86_64-unknown-linux-gnu` без указания версии прошла без предупреждений.

- **Плотные скульптуры** (`zengine-model/src/multires.rs`, `capacity`): при пересчёте Catmull–Clark промежуточная сетка хранится в памяти целиком. Сейчас доступно до 6 уровней и 2 млн граней на деталь. Для более плотных сеток нужен локальный пересчёт участков.

- **Морфы и деформер вершин (`Morphs::of` / `Morphs::of_mesh`):** чистые blend shapes (до 64 форм) считаются на GPU в compute-шейдере `CSMorph` без перезаливки VB; CPU-путь остался для `VertexDeformer` / `Cloth` (пересчитывает нормали поворотом по поверхности) и WebGL 2 без compute; морфы и анимации весов из glTF работают на `SkinnedMeshRenderer` и `MeshRenderer`; `ZEngine.Mesh` (с `uv2` и `RecalculateBounds()`) пока используется для `ScriptedImporter` (без runtime-создания GPU-мешей из C#).
- **Второй UV и Detail maps:** второй UV (`uv1`) работает у `SkinnedMeshRenderer` и у не-скинненых `MeshRenderer` без лайтмапов; Detail maps работают в Standard, имеют хелперы в `ZEngine.hlsl` (`ZEngineDetailMask`, `ZEngineApplyDetailAlbedo`, `ZEngineApplyDetailNormal`) для пользовательских шейдеров и импортируются из glTF (`KHR_materials_detail` / `ZENGINE_materials_detail` / `extras`); осталось: `MeshRenderer` с лайтмапами делит слот `uv2`, `TEXCOORD_2+` не импортируются.
- **Сглаживание (Auto = SMAA 1x, FXAA, TAA = FSR 3.1 scale 1):** SMAA поддерживает поиск диагоналей и защиту мелкой высококонтрастной шахматки (`SmaaDiagWeights`, `SmaaIsChecker`); осталось: своего дешёвого TAA нет, камеры поверх чужого кадра или в текстуру используют SMAA, сглаживание идёт после каждой камеры, MSAA нет.
- **Хвосты своих бэкендов (D3D12 / Vulkan / WebGPU / WebGL 2):**
  - Vulkan: shared-блоки растут адаптивно (`16→32→64 MiB` device-local, `4→8 MiB` host-visible), `DEVICE_ADDRESS` включается только для буферов, `build_accel` синхронизирует все шейдерные стадии; барьеры после сборки AS всё ещё не доказываются слоем Khronos syncval.
  - WebGL 2: без compute/теней/зондов, линковка освещённой программы 5–7 с.
