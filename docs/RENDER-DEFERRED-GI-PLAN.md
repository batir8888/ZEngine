# План: Deferred+ (Clustered Deferred), 3D DDGI и 2D Radiance Cascades

Статус: **направление** (требует поэтапного согласования и замеров после каждого этапа).  
Связанные пункты: `G-4`, `G-5`, `G-6` в [BACKLOG.md](BACKLOG.md).

## 1. Цель и базовая точка

**Результаты исследований от 27.12.2026.** По [замерам на Main.scene](bench-log/2026-12.md#visibility-buffer-и-restir-gi)
прототип G-4.7 не прошёл порог 15 % ни в одном разрешении. Сохранили исходный G-buffer.
G-5.6 доступен через `quality.nearGi = "RtxHigh"`. Для текущей камеры нужны постобработка
и автоматическое освещение сцены. Если аппаратная трассировка недоступна, ближний свет рассчитывает SSRTGI.

- Разделить 2D GI и 3D GI: настоящие экранные **2D Radiance Cascades** оставить только для 2D-рендера (`lights2d.rs`), а текущий 3D-код `radiance_cascades` заменить/переработать в **3D DDGI** с аппаратным `RayQuery` (DXR 1.1 / Vulkan) и быстрым прокси-BVH fallback.
- Добавить **Deferred+ (Clustered Deferred с compute-шейдингом света)** вторым режимом в `.rpipeline` (`PipelineRendererKind::Deferred`) поверх уже существующей кластерной сетки света `light_clusters.rs` (`16×9×24`). **Forward+ сохраняется** для WebGL 2, прозрачности, частиц, MSAA-сцен и произвольных пользовательских `.shader`.
- Закрыть две главные оставшиеся проблемы на тяжёлых лесных сценах:
  1. Helper lanes 2×2 пиксельных квадов на мелкой геометрии листвы/травы (`GPU.Opaque = 4,80 мс`, из них `ZPrepass = 1,55 мс` и шейдинг `~3,25 мс`).
  2. Выпадение кастомных шейдеров (`FoliageSSS`) из G-buffer (`SSRTGI`, `SSAO`, контактные тени, `SSR`) и высокая цена программной трассировки cutout-мешей в GI (`GPU.Probes = 1,31 мс`, пики до `3,76 мс`).

### Базовая точка (`ConiferousForest/Assets/Scenes/Main.scene`, RTX 4050 Laptop GPU, D3D12, коммит `936f6d0`)

- **720p (600 кадров):** `100,0 FPS` (`10,00 мс`, `p50=9,65`, `p95=13,22`, `p99=14,46`), `DC=60`, `mem=995,6 МБ`.
- **1080p (300 кадров):** `68,0 FPS` (`14,72 мс`, `p50=14,27`, `p95=19,25`, `p99=21,61`), `DC=60`, `mem=1000,8 МБ`.
- **GPU (720p, установившиеся кадры):** `GPU.Opaque=4,80 мс` (`ZPrepass=1,55 мс`), `GPU.Probes=1,31 мс` (`min=0,11`, `max=3,76`), `GPU.Shadows=1,27 мс`, `GPU.PostProcess=1,25 мс` (`ScreenLighting=0,98 мс`).

## 2. Целевая архитектура

```mermaid
flowchart TD
    ZPrepass["ZPrepass (opaque + cutout)"] --> GBuffer["G-Buffer Pass (MRT + ShadingModel ID)"]
    GBuffer --> DDGI["3D DDGI (RayQuery / Proxy BVH fallback)"]
    GBuffer --> DeferredLight["Compute Deferred+ Lighting (light_clusters + PCSS + DDGI)"]
    DDGI --> DeferredLight
    DeferredLight --> ScreenGI["SSRTGI / Contact Shadows / SSR (единый G-Buffer, включая листву)"]
    ScreenGI --> FwdFallback["Forward+ (прозрачность, стекло, частицы, non-GBuffer custom)"]
    FwdFallback --> Post["Post-Process / TAA / SMAA"]
```

### Компактный формат G-buffer (`G-4.1`)

| Таргет | Формат | Каналы | Назначение |
|---|---|---|---|
| `GBuf0` | `RGBA8UnormSrgb` (или `RGBA8Unorm`) | `albedo.rgb`, `ao` | Базовый цвет + локальный AO (один канал экономит bandwidth) |
| `GBuf1` | `RGBA16Float` (или `RG10A2` / `RGBA8`) | `octNormal.xy`, `roughness`, `metallic` | Мировая октаэдрическая нормаль + PBR-свойства |
| `GBuf2` | `RGBA8Unorm` | `shadingModel` (`u8`: `Default`, `FoliageSSS`, `ClearCoat`, `Unlit`), `subsurface`, `specularScale`, `flags` (`receiveShadows`, `lightmapped`) | Расширяемость без раздувания G-buffer |
| `GBuf3` *(опц., для emission/SSS tint/baked LM)* | `R11G11B10Float` (или `RGBA16Float`) | `emission.rgb` / `extra.rgb` | Свечение и/или цвет SSS-просвечивания (`_SssColor` для листвы) |
| `Depth` | `Depth32Float` (Reversed-Z) | `z` | Позиция восстанавливается по глубине и `invViewProj` |

- Целевой бюджет bandwidth в 1080p: не выше `24–32 байт/пиксель` на запись G-buffer (на `GBuf0..2` — `16 байт/пиксель` при `RGBA8` нормалях или `20 байт/пиксель` с `RGBA16F` нормалями).
- `GBuf3` выделять лениво, если включён emission/custom SSS-tint или HDR-эмиссия.

### Совместимость с пользовательскими шейдерами и `FoliageSSS`

- Существующие `.shader` без нового `LightMode = "GBuffer"` автоматически попадают в **Forward+ допроход** после `Deferred+` (полная обратная совместимость).
- Шейдеры с `Tags { "LightMode" = "GBuffer" }` (начиная со встроенного `Standard` и эталонного `FoliageSSS.shader`) пишут в `GBuf0..3` и получают все преимущества `Deferred+`, `DDGI`, `SSRTGI`, `SSAO` и контактных теней.
- Вынесение `ZEnginePackGBuffer(...)` / `ZEngineUnpackGBuffer(...)` в `ZEngine.hlsl`.

## 3. Полный список задач

### Этап 0 — Подготовка и быстрый выигрыш (G-5a, без смены рендер-пайплайна)

| ID | Задача | Затрагиваемые файлы | Зависимости | Критерий приёмки |
|---|---|---|---|---|
| **G-5.0** | **Прокси-геометрия и альбедо крон в `rc_scene`** — для батчей с `shadow_proxy` передавать упрощённый меш (60–360 треуг., без alpha-test), но сохранять средний цвет `albedo` из основного материала кроны; отсекать мелкую траву/папоротник для дальних каскадов (`c >= 2`) | `renderer/rc_scene.rs`, `renderer/draw_list.rs`, `shaders/radiance_cascades.hlsl` | — | `GPU.Probes` в `ConiferousForest` (720p) ≤ `0,45 мс` при сохранении яркости `Mid spruce` / `Right trunk` в пределах ±5/255 от `eng_r2fix_vista.png` |
| **G-4.0** | **Расширение `PipelineRendererKind`** — добавить `Deferred` в `.rpipeline`, сериализацию, валидацию и fallback на `Forward` для WebGL 2 / GPU без compute | `pipeline.rs`, `zengine-editor-core` / инспектор `.rpipeline`, `zengine-cli` | — | `.rpipeline` roundtrip-тест проходит для `Forward` и `Deferred`, WebGL 2 автоматически падает обратно в `Forward` с предупреждением |

### Этап 1 — Deferred+ (Clustered Deferred с compute lighting)

| ID | Задача | Затрагиваемые файлы | Зависимости | Критерий приёмки |
|---|---|---|---|---|
| **G-4.1** | **Формат G-buffer и таргеты в `RenderGraph`** — описать `GBuf0..2` (+ ленивый `GBuf3`), выделение/пересоздание по ресайзу, очистку и единые `PipelineKey` | `renderer/own/scene/mod.rs`, `renderer/own/post.rs`, `renderer/graph.rs`, `shaders/zengine.hlsl` | G-4.0 | Юнит-тесты упаковки/распаковки `octNormal` и `shadingModel`, отсутствие роста VRAM на `Forward` |
| **G-4.2** | **G-buffer проход для `Standard` и инстансов** — `PSMeshGBuf`, `VSMeshInst` / `VSMeshLMInst` / `VSSkinned` (bindless и non-bindless), с переиспользованием `ZPrepass + Equal-Z` и `CSInstanceCull` / `CSOcclusionBatch*` | `shaders/builtin.hlsl`, `renderer/own/scene/forward.rs`, `renderer/own/scene/mod.rs` | G-4.1 | `DC` ≤ `60` на `Main.scene`, все непрозрачные и cutout `Standard`-меши корректно заполняют G-buffer |
| **G-4.3** | **Поддержка `LightMode = "GBuffer"` в кастомных `.shader` и `FoliageSSS`** — парсер тега, компиляция варианта G-buffer, перенос `FoliageSSS.shader` на модель `shadingModel = FoliageSSS` с записью `subsurface` / `sssColor` | `shader.rs`, `custom.rs`, `renderer/own/custom.rs`, `ConiferousForest/Assets/Shaders/FoliageSSS.shader` | G-4.2 | Листва попадает в G-buffer, участвует в `SSRTGI`/`SSAO`/контактных тенях; шейдеры без `GBuffer`-прохода рисуются в Forward+ допроходе без регрессий |
| **G-4.4** | **Compute-проход `CSDeferredLighting`** — восстановление позиции из `Depth`, распаковка G-buffer, цикл по `zengineLightGrid` (`16×9×24`), PCSS-тени (с сохранением кэша), ветвление по `shadingModel` (`Default`, `FoliageSSS` backlit SSS, `ClearCoat`, `Unlit`), запись прямого/непрямого света в `HDR` и `gi_indirect`/`gi_diffuse` | `shaders/deferred_lighting.hlsl` (новый), `renderer/own/scene/deferred.rs` (новый), `renderer/own/scene/mod.rs` | G-4.2, G-4.3 | Работают все типы света и локальные тени; паритет по картинке с Forward+ (`meanAbsRGB ≤ 4/255` на тестовых сценах); `GPU.Opaque + Deferred` быстрее или на уровне Forward+ на `Main.scene` и ≥ +30% на сцене с 100+ лампами |
| **G-4.5** | **Forward+ допроход и прозрачность** — после `CSDeferredLighting` дорисовать прозрачные объекты, частицы, воду, стекло и кастомные шейдеры без `GBuffer`-прохода с общим `Depth` и `opaque_color_copy`/`opaque_depth_copy` | `renderer/own/scene/forward.rs`, `renderer/own/scene/deferred.rs` | G-4.4 | Стекло, вода, частицы, skybox и debug-оверлеи (wireframe/overdraw) рисуются идентично Forward+ |
| **G-4.6** | **Интеграция `Deferred+` с пост-обработкой, `SSRTGI`, `SSR`, `SMAA`/`TAA` и `FrameDebugger`** — подключить общий G-buffer, добавить таймеры `GPU.GBuffer`, `GPU.DeferredLight`, `GPU.ForwardFallback` | `renderer/own/post.rs`, `renderer/own/timers.rs`, `capture.rs` | G-4.4, G-4.5 | Все треки видны в `zengine profile capture --game`; `compare` в `ConiferousForest` на 720p/1080p записан в `docs/bench-log/` |
| **G-4.7** *(опц., R&D)* | **Visibility Buffer для листвы и плотных мешей** — растеризация `instanceId + primitiveId` вместо полного G-buffer для сверхмелких треугольников, последующая материализация в compute | `renderer/own/scene/deferred.rs`, `shaders/deferred_lighting.hlsl` | G-4.4 | Принимать только при подтверждённом приросте ≥ 15% на `GPU.Opaque` в `ConiferousForest` (720p/1080p) |

### Этап 2 — 3D Real-time GI (DDGI + RayQuery + Proxy BVH fallback)

| ID | Задача | Затрагиваемые файлы | Зависимости | Критерий приёмки |
|---|---|---|---|---|
| **G-5.1** | **Выделение интерфейса `Gi3dBackend` и отделение 3D от `radiance_cascades`** — вынести 3D-зонды в `renderer/own/ddgi.rs` и `shaders/ddgi.hlsl`, оставив название и API `radiance_cascades` для 2D | `renderer/own/radiance_cascades.rs` → `ddgi.rs`, `renderer/rc_scene.rs`, `renderer/mod.rs` | G-5.0 | Нулевые регрессии в существующих тестах GI и визуальном паритете на `ConiferousForest` |
| **G-5.2** | **DDGI-зонды с моментами глубины (тест Чебышёва)** — хранить `irradiance` (`RGBA16F` или `R11G11B10F` октаэдрический атлас) + `distance / distance²` (`RG16F`) с гистерезисом, весом по углу/расстоянию/видимости и `probe relocation` из стен/стволов | `shaders/ddgi.hlsl`, `renderer/own/ddgi.rs`, `shaders/zengine.hlsl` (`ZEngineProbes`) | G-5.1 | Устранение light leaking на закрытой тестовой комнате с тонкой стеной и под пологом леса; время сэмплирования не хуже текущего `ZEngineProbes` |
| **G-5.3** | **Аппаратный `RayQuery`-бэкенд (DXR 1.1 / Vulkan)** — переиспользовать `build_blas`/`build_tlas` из `own/raytracing.rs`, построить постоянные `OPAQUE` BLAS (в т.ч. для `shadow_proxy` деревьев) и обновлять TLAS инкрементально; трассировка зондов в `CSDdgiTrace` через `RayQuery` | `renderer/own/raytracing.rs`, `renderer/own/ddgi.rs`, `shaders/ddgi.hlsl`, `d3d12.rs`, `vulkan.rs` | G-5.2 | На RTX 4050 при том же или большем числе лучей `GPU.Probes` ≤ `0,4 мс` в `ConiferousForest` (720p); на GPU без `ray_queries()` — автоматический fallback на прокси-BVH |
| **G-5.4** | **Двухстороннее обновление каскадов и адаптивный бюджет** — приоритет ближним зондам/изменившимся объектам/динамическому солнцу, раздельные бюджеты лучей для `RayQuery` и `Proxy BVH`, плавная EMA-стабилизация (сохранить текущее `0,96/0,04`), 2-й отскок через чтение предыдущего атласа DDGI в `CSDdgiTrace` | `renderer/own/ddgi.rs`, `shaders/ddgi.hlsl`, `pipeline.rs` | G-5.2, G-5.3 | Быстрый отклик при повороте солнца (< 0,5 с на видимую стабилизацию), отсутствие пиков > 2× среднего `GPU.Probes` |
| **G-5.5** | **Контактный ближний GI и интеграция с `Deferred+` G-buffer** — включить `FoliageSSS` и все `GBuffer`-материалы в `SSRTGI` (`PSGiTrace`) и контактные тени, настроить плавный бленд DDGI (дальний/диффузный) + SSRTGI (ближний/микро-AO) без двойного затемнения | `shaders/builtin.hlsl`, `renderer/own/post.rs`, `shaders/deferred_lighting.hlsl` | G-4.4, G-5.2 | Нет двойного AO / «грязных» крон, улучшена контактная детализация у корней деревьев, папоротника и валунов |
| **G-5.6** *(опц., RTX High)* | **ReSTIR GI для ближнего диффузного GI (вместо `SSRTGI`)** — 1 луч/пиксель через `RayQuery`, пространственно-временной ресемплинг, денойзинг по G-buffer и motion vectors | `shaders/restir_gi.hlsl`, `renderer/own/post.rs`, `renderer/own/temporal.rs` | G-4.4, G-5.3 | Выделенный режим качества в `.rpipeline`, fallback на `DDGI + SSRTGI` без DXR |

### Этап 3 — 2D Radiance Cascades (отделение и развитие для 2D-рендера)

| ID | Задача | Затрагиваемые файлы | Зависимости | Критерий приёмки |
|---|---|---|---|---|
| **G-6.1** | **Изоляция 2D Radiance Cascades** — убрать привязку `lights2d` к 3D-зондам и зарезервировать имя `radiance_cascades` за 2D экранной реализацией; перенести 3D-путь полностью на `ddgi` | `renderer/lights2d.rs`, `renderer/own/scene/overlays.rs`, `renderer/own/radiance_cascades.rs` | G-5.1 | Чистое разделение модулей и настроек в `.rpipeline`, 3D-сцены не тянут 2D RC и наоборот |
| **G-6.2** | **Экранные 2D Radiance Cascades для `lights2d`** — генерация 2D SDF / JFA из 2D-окклюдеров (`WorldShadowCaster2d`), иерархия экранных каскадов (N уровней с удвоением интервала и слиянием сверху вниз), поддержка цветных эмиссивных спрайтов и мягких теней | `shaders/radiance_cascades_2d.hlsl` (новый), `renderer/lights2d.rs`, `renderer/own/scene/overlays.rs` | G-6.1 | Работает при > 100 2D-источниках без лимитов, тест паритета и замер в 1080p (< `1,0 мс` на десктопе) |
| **G-6.3** | **Настройки 2D RC и fallback для WebGL 2** — опции в `.rpipeline` (`enabled`, `cascades`, `rayCount`), откат к существующему 2D-свету на WebGL 2 без compute | `pipeline.rs`, `renderer/lights2d.rs` | G-6.2 | Сцена 2D собирается и работает на D3D12, Vulkan, WebGPU и с откатом на WebGL 2 |

### Этап 4 — Верификация, профилирование и документация

| ID | Задача | Критерий приёмки |
|---|---|---|
| **G-7.1** | **Регрессионные тесты и бенчмарки** — `cargo test -p zengine-render`, тесты `opt_tests` / `ddgi` / `deferred`, A/B-прогоны `ConiferousForest` (720p и 1080p), `SnowLevel`, `Meshes5k` и стресс-сцены на 200+ динамических ламп | Все юнит-тесты зелёные; сводка CPU/GPU и визуальные сравнения `до/после` зафиксированы в `docs/bench-log/YYYY-MM.md` |
| **G-7.2** | **Документация для авторов шейдеров и `.rpipeline`** — описать `LightMode = "GBuffer"`, модели шейдинга, переключение `Forward` / `Deferred` и миграцию пользовательских `.shader` | Обновлены `docs/ARCHITECTURE.md` и справка шейдеров |

## 4. Порядок выполнения и риски

1. **Рекомендуемый порядок:** `G-5.0` → `G-4.0` → `G-4.1..G-4.6` → `G-5.1..G-5.5` → `G-6.1..G-6.3` → `G-7.1..G-7.2` (опциональные `G-4.7` и `G-5.6` — только после замеров).
2. **Главные риски и смягчение:**
   - *Два пути шейдинга:* общий `ZEngine.hlsl`, общие `light_clusters` и тени; `Forward` остаётся эталоном для сравнения.
   - *Bandwidth G-buffer в 1080p/1440p:* жёсткий лимит на формат `GBuf0..2`, ленивый `GBuf3`, профилирование `GPU.GBuffer` + `GPU.DeferredLight` против `GPU.Opaque`.
   - *Трудности DXR 1.1 syncval на Vulkan:* перепроверить барьеры после `build_blas`/`build_tlas` (связано с хвостом по Vulkan в [BACKLOG.md](BACKLOG.md)).
   - *Устаревание `FoliageSSS` и кастомных шейдеров:* обратная совместимость через автоматический Forward+ допроход для всех шейдеров без `LightMode = "GBuffer"`.
   - *Потеря крон в GI при чанкинге (урок раунда 2):* при переходе на `ddgi` / `RayQuery` обязательно проверять, чтобы чанкованные кастомные батчи попадали в прокси-BVH и TLAS, и сверять региональную яркость (`Mid spruce`, `Right trunk`, `Shadowed dirt`).
