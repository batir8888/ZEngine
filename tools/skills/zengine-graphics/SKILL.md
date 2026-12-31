---
name: zengine-graphics
description: "Настраивай изображение игры в ZEngine. Применяй для материалов PBR, света, теней, GI, камеры, постобработки, HLSL, Shader Graph, VFX, выбора режима геометрии в .rpipeline, meshlets, Work Graphs и диагностики артефактов."
---

# Изображение и шейдеры ZEngine

**Взаимодействуй с ZEngine только через CLI `zengine` и публичный C# API движка.** Не управляй GUI, не вызывай RPC и внутренние функции напрямую, не читай и не изменяй файлы сцен, префабов, моделей `.zmodel`, метаданных и настроек в обход этих интерфейсов. Если оба интерфейса не поддерживают нужную операцию, сообщи об ограничении.

## Локализуй дефект по одному кадру

Зафиксируй сцену, камеру, разрешение и время прогрева. Сними исходный и изменённый кадры с разными именами. В PowerShell `$z` — путь к CLI, `$project` — проект, `$scene` — путь `Assets/...scene`.

```powershell
& $z -p $project scene get 'Main Camera' --scene $scene --json
& $z -p $project schema component PostProcess --json
& $z -p $project run --headless --scene $scene --frames 60 --size 1280x720 --screenshot "$project/Temp/before.png" --json
```

Проверь `data.logErrors` и открой кадр. Подставь реальное имя камеры. У движущегося объекта оцени также смену кадров, особенно при TAA, FastTAA и апскейле.

У нового проекта создаётся `Assets/Settings/DefaultPipeline.rpipeline`, где по умолчанию включены `autoLighting` и `quality.dynamicResolution`. Проверь активный пайплайн через `project settings get renderPipeline --json` (или `qualityLevels`), а его параметры — через `asset info <путь.rpipeline> --json`. В плеере после прогрева внутреннее разрешение сцены может снизиться при неизменном размере PNG. В режиме бенчмарка и при FSR 3.1 автоматическая подстройка масштаба отключена. Для сравнения резкости учитывай фактический масштаб рендера.

При настройке обзора мышью проверь `Cursor.lockState` и `Cursor.visible`. При старте по умолчанию это `Locked` и `false`. В интерактивном меню выставь `None` и `true`, отключи вращение камеры. Проверяй наведение через `player input` по реакции меню. Системный указатель может отсутствовать на снимке.

| Симптом | Как разделить причины |
|---|---|
| Объект исчез | Проверь `active`, маску камеры, `nearClip`, `farClip`, масштаб и Cull. Лицевой обход по часовой стрелке, глубина Reversed-Z. Для материала сравни тот же меш со стандартным шейдером. |
| Неверный цвет или блеск | `MeshRenderer.tint` умножается на цвет материала. Например, на `builtin:Blue` оранжевый tint даёт почти чёрный шар. Сравни с `builtin:Default`. Осмотри Normals и UV Checker. Для второго UV проверь, занят ли канал лайтмапом. Зонд отражений и непрямое освещение проверяй раздельно. |
| Сцена пересвечена | Проверь автоматическую экспозицию, затем тонмаппинг, интенсивность света и bloom. Линейный HDR проходит через PostProcess камеры и Volume с весом, приоритетом и областью. Для локального эффекта проверь кадр за границей Volume. |
| Пропали тени | Сверь `Light.shadows`, `lightmapping`, `castShadows`, `receiveShadows` и bias. При запекании проверь Contribute GI. WebGL 2 имеет отдельные ограничения. |

Например, для камеры без PostProcess добавь `scene component add 'Main Camera' PostProcess --props '{"bloom":true,"bloomThreshold":1.2,"bloomIntensity":0.2}'` в PowerShell 7.3+. У существующего компонента меняй одно поле через `scene component set`. Запекание `lighting bake <сцена> --samples 2048` требует закрытого редактора и меняет ссылку сцены на LightingData.

## Геометрия и активный Render Pipeline

Для нового проекта и старых `.rpipeline` без поля `quality.geometryMode` действует **Auto**. Специальный запуск не нужен. Проверь привязку через `project settings get renderPipeline --json` и `project settings get qualityLevels --json`. Создать новый `.rpipeline` можно через `asset create pipeline Assets/Settings/Custom.rpipeline --props '{...}'`. В игре активную ссылку показывает `ZEngine.Rendering.RenderPipelineManager.activePipelineAsset`. Пустая ссылка соответствует встроенным настройкам. Для ручной настройки подскажи пользователю выбрать ассет `.rpipeline`, поле **Geometry**, нажать **Apply** и при необходимости **Use As Default Pipeline** (или назначить его уровню качества в **Project Settings → Quality**).

| Geometry | Когда использовать |
|---|---|
| Auto | Обычная работа. У одиночного непрозрачного меша от 8192 треугольников, заметно выходящего за границу камеры, движок пробует Mesh Shaders на D3D12 или Compute + MDI. В остальных случаях сохраняет штатную отрисовку, включая инстансинг. |
| Standard | Контрольное изображение и базовое время. Штатное отсечение объектов и инстансинг остаются включёнными. |
| Compute + MDI | Проверка отсечения кластеров в проходе глубины на D3D12 и Vulkan. |
| Mesh Shaders | Проверка прохода глубины на D3D12 с поддержкой DispatchMesh. |
| Work Graphs | D3D12. Для поддерживаемой геометрии отбор объектов, LOD, Hi-Z и группировка команд по материалам. Общий список для глубины и окраски. Проверь мелкие экземпляры отдельно. |
| Vulkan DGC | Сравнение генерации индексных команд через VK_NV_device_generated_commands с обычным MDI на Vulkan. |

При отсутствии поддержки графа или mesh shaders возможен переход на compute, затем на штатную отрисовку. В вебе остаётся Standard. Для проверки включи обычный Shaded без захвата Frame Debugger. В Game с окклюзией проверь движение камеры и открытие ранее скрытых объектов. В Scene окклюзия отключена. Для сравнения режимов см. `zengine-build`.

## Новый шейдер и проверка проходов

1. Для исходной структуры возьми `asset create shader Assets/Shaders/Surface` или соседний шейдер проекта. Проверь привязку свойств материала, `#include "ZEngine.hlsl"` и преобразование `ZEngineObjectToClip`. Для вариаций на экземплярах проверь `MaterialPropertyBlock`.
2. Для Deferred+ проверь проход с `Tags { "LightMode" = "GBuffer" }` и упаковку `ZEnginePackGBuffer*`. Шейдеры без такого прохода и прозрачность попадают в Forward+. В профиле разделяй `GPU.GBuffer`, `GPU.DeferredLight` и `GPU.ForwardFallback`. Для непрямого света проверь `GPU.Probes`.
3. Выполни `shader compile Assets/Shaders/Surface.shader --json`, затем `shader check --json`. Для отдельного HLSL укажи `--entry` и `--stage vs|ps|cs`. Проверь список файлов и диагностику, затем кадр именно с этим материалом.
4. В веб-сборке шейдеры переводятся заранее. На WebGL 2 нет compute, VFX Graph, теней и зондов отражений. Предусмотри доступный вариант эффекта. Для чтения буфера в браузере используй `AsyncGPUReadback`. Проверь запрошенный бэкенд и укажи, какие варианты удалось запустить.
