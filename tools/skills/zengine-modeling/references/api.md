# Справочник C# API (`ZEngine.Modeling`) и RPC (`model.*`)

> **Рекомендуемый путь использования подсистемы моделирования** — либо **CLI-команды** (`zengine model ...`), либо **C# API** (`ZEngine.Modeling` внутри редакторских скриптов, `zengine scripts eval` и `[CliCommand]`). Оба пути автоматически уведомляют редактор об изменении `.zmodel` и обновляют экземпляры на сцене. RPC-методы `model.*` и мосты `editor.model.*` являются транспортным слоем, который используют CLI (`--live`), C# API и внешние интеграции.

Исходники: `managed/ZEngine/EditorApi/Modeling.cs`, `rust/crates/zengine-remote/src/methods.rs`, `rust/crates/zengine-remote/src/ops/model.rs`, `rust/crates/zengine-editor-scripting/src/editor_scripting.rs`.

---

## 1. C# API: `ZEngine.Modeling.ModelTools`

Статический класс для файловых операций над `.zmodel` и прямого вызова любого RPC `model.*`. Все методы, возвращающие `JsonDocument`, нужно освобождать (`using`). При `ok: false` или недоступности редактора выбрасывается `InvalidOperationException`.

| Метод | Назначение | RPC под капотом |
|---|---|---|
| `Call(string method, object? parameters = null)` | Универсальный вызов любого метода `model.*` | `<method>` |
| `Create(string assetPath, object? primitive = null, string? name = null, string? part = null)` | Создать `.zmodel` из примитива (по умолчанию куб) | `model.new` |
| `ImportAsset(string srcAssetPath, string dstZModelPath, bool quadrangulate = true)` | Импортировать `.glb`/`.gltf`/`.fbx` в `.zmodel` | `model.from_asset` |
| `BuildRecipe(object recipeOrPath, string outZModelPath, string? exportGlb = null, string? sheetPng = null, bool check = true)` | Собрать JSON-рецепт в `.zmodel` | `model.build` |
| `BuildWithHistory(object recipeOrPath, string outZModelPath, string? exportGlb = null, string? sheetPng = null, bool check = true)` | То же, с историей (`history = true`) | `model.build` |
| `History(string modelPath, string action = "list", string? name = null, int? id = null, bool dryRun = false)` | `list`/`show`/`checkpoint`/`undo`/`redo`/`switch` | `model.history` |
| `Brush(string action, string? source = null, string? outPath = null, object? opts = null, bool dryRun = false)` | Управление кистями `.zbrush.json` | `model.brush` |
| `CreateBrush(string outPath, string name, byte[][] mask, object stroke, object? channels = null, string[]? tags = null)` | Записать матрицу байт (0–255) как кисть (без Base64) | `model.brush` (`create`) |
| `ValidateRecipe(object recipe)` | Проверить рецепт без записи файлов | `model.validate_recipe` |
| `RecipeSchema()` | Вернуть JSON Schema `Recipe`/`RecipeStep` | `model.schema` |
| `Calibrate(string modelPath, object opts)` | Калибровка камеры по 3D↔2D точкам | `model.calibrate` |
| `Fit(string modelPath, object opts, bool apply = false, string? outPng = null, bool includeStep = false)` | Подгонка силуэтов и ориентиров | `model.fit` |
| `Inspect(string modelPath, string? part = null, object? opts = null)` | Инспекция граней, петель, колец и `reference` | `model.inspect` |
| `Measure(string modelPath, object[] measures, bool evaluated = true)` | Геометрические измерения | `model.measure` |
| `Explain(string modelPath, object opts)` | Трассировка детали/грани/ошибки по рецепту | `model.explain` |
| `Preview(string modelPath, object[] steps, string outPng, object? opts = null, object? checks = null)` | Предпросмотр шагов в памяти (PNG до/после) | `model.preview` |
| `Diff(string modelPath, string other, string? outPng = null, object? opts = null, float? scaleM = null)` | Сравнение двух моделей и карта отклонений | `model.diff` |
| `Repair(string modelPath, object repair, bool apply = false, string? outPng = null, object? opts = null, object? checks = null)` | Предпросмотр или применение ремонта | `model.repair` |
| `Check(string modelPath, string? part = null, object? opts = null)` | Проверка топологии, контактов, условий, бюджета, GPU-профиля | `model.check` |
| `Describe(string modelPath, bool evaluated = true)` | Числовая сводка частей, материалов, тегов, морфов и рига | `model.describe` |
| `RenderSheet(string modelPath, string outPng, object? opts = null)` | CPU-лист видов (`--ref`, `--pick`, позы, режимы) | `model.sheet` |
| `ExportGlb(string modelPath, string outGlb)` | Экспорт `.zmodel` в `.glb` | `model.export` |
| `ExportMap(string modelPath, string outPng, string channel, int material = 0)` | Экспорт встроенной PBR-карты в PNG | `model.export` |
| `UnwrapUv(string modelPath, string method = "lscm", string? part = null, int marginPx = 4, int atlasSize = 1024)` | UV-развёртка | `model.uv` |
| `BakeMaps(string modelPath, string lowPart, string highPart, string[] maps, string? outDir = null, int size = 512, bool embed = false)` | Запекание highpoly → lowpoly | `model.bake` |
| `GenerateLods(string modelPath, float[] ratios, string? part = null)` | Генерация LOD через QEM | `model.lod` |

Для `pack`, `optimize` и `pbr_sheet` используй `ModelTools.Call("model.pack", ...)`, `ModelTools.Call("model.optimize", ...)` и `ModelTools.Call("model.pbr_sheet", ...)`.

---

## 2. C# API: `ZEngine.Modeling.ModelSession`

Сессия в памяти над живым дескриптором `ModelDocument` в Rust (цепочка вызовов, `IDisposable` — всегда использовать `using`).

| Метод / свойство | Назначение |
|---|---|
| `uint Handle { get; }` | Числовой идентификатор сессии |
| `static Create(string name = "Model", object? initialPrimitive = null)` | Новая сессия (примитив опционален) |
| `static Open(string zmodelPath)` | Открыть существующий `.zmodel` |
| `Step(object recipeStep)` | Выполнить любой из 126 шагов `RecipeStep` (возвращает `this`) |
| `AddPart(string name, object primitive, float3 position = default, float3 rotationDeg = default)` | `new_part` |
| `Extrude(object faceQuery, float dist = 0f, float3? offset = null, float? scale = null, bool individual = false, string? part = null, string? tagTop = null, string? tagSides = null)` | `extrude` |
| `ExtrudeAlong(object faceQuery, IReadOnlyList<float3> points, float[]? scale = null, bool circle = false, int smoothSubsteps = 0, string? part = null)` | `extrude_along` |
| `Inset(object faceQuery, float thickness, float depth = 0f, bool individual = false, string? part = null, string? tagInner = null, string? tagRim = null)` | `inset` |
| `Bevel(object edgeQuery, float width, int segments = 2, float profile = 0.5f, string? part = null)` | `bevel` |
| `LoopCut(object edgeQuery, int cuts = 1, float factor = 0.5f, string? part = null)` | `loop_cut` |
| `BridgeFaces(object facesA, object facesB, int segments = 2, string? part = null)` | `bridge_faces` |
| `Halve(string axis = "x", bool keepPositive = true, string? part = null)` | `halve` |
| `AddModifier(object modifier, string? part = null)` | `add_modifier` |
| `ApplyModifiers(string? part = null)` | `apply_modifiers` |
| `Sculpt(object sculptOp, string? part = null)` | `sculpt` |
| `Paint(object[] layers, int material = 0, int size = 512, string? part = null, int[]? baseColor = null)` | `paint` (канал `albedo`) |
| `PaintMap(string channel, object[] layers, int material = 0, int size = 512, string? part = null, float? baseValue = null, int? level = null)` | `paint` (любой PBR-канал) |
| `Multires(int? levels = null, int? level = null, object? sculpt = null, string? part = null, bool clearLevel = false)` | `multires` |
| `Displace(float strength, int material = 0, float midlevel = 0.5f, string? part = null, int? level = null)` | `displace` |
| `VoxelRemesh(float voxelSize = 0.05f, float smoothUnionK = 0f, string[]? mergeParts = null, string? part = null)` | `voxel_remesh` |
| `Boolean(string cutterPart, string mode, bool removeCutter = true, string? part = null)` | `boolean` |
| `UnwrapUv(string method = "lscm", int marginPx = 4, int atlasSize = 1024, string? part = null)` | `uv_unwrap` |
| `GenerateLods(float[] ratios, string? part = null)` | `generate_lods` |
| `RigHumanoid(float height = 1.75f)` | `rig_from_template` (`humanoid`) |
| `AutoSkin(string? part = null)` | `auto_skin` |
| `Check(object? opts = null)` | Проверка документа в памяти (`JsonDocument`) |
| `Describe()` | Числовая сводка документа в памяти (`JsonDocument`) |
| `RenderSheet(string outPng, object? opts = null)` | CPU-лист видов без сохранения файла (`JsonDocument`) |
| `Save(string assetPath)` | Сохранить `.zmodel` (с горячим обновлением сцены) |
| `ExportGlb(string outGlbPath)` | Экспортировать вычисленный `.glb` |
| `Dispose()` | Закрыть сессию и освободить память (`editor.model.session.close`) |

---

## 3. RPC-методы `model.*` (32 метода)

Диспетчер находится в `rust/crates/zengine-remote/src/ops/model.rs`, контракты — в `rust/crates/zengine-remote/src/methods.rs`. Все мутирующие методы поддерживают флаг `dryRun: true`. 31 метод имеет область `Scope::Assets`, `model.pbr_sheet` — `Scope::Editor` (требует живого GPU-рендерера редактора).

| Метод | Изменяет | Обязательные параметры | Необязательные параметры |
|---|---|---|---|
| `model.new` | да | `path` | `name`, `part` (`Body`), `primitive`, `dryRun` |
| `model.from_asset` | да | `src`, `dst` | `quadrangulate` (`true`), `dryRun` |
| `model.build` | да | `recipe`, `out` | `exportGlb`, `sheet`, `check`, `history`, `dryRun` |
| `model.brush` | да | `action` (`list`\|`create`\|`inspect`\|`import`\|`capture`\|`preview`\|`export`\|`users`\|`update`) | `source`, `opts`, `out`, `dryRun` |
| `model.history` | да | `model`, `action` (`list`\|`show`\|`checkpoint`\|`undo`\|`redo`\|`switch`) | `name`, `id`, `dryRun` |
| `model.op` | да | `model`, `step` | `dryRun` |
| `model.batch` | да | `model`, `steps` | `dryRun` |
| `model.modifier` | да | `model`, `action` (`add`\|`remove`\|`clear`\|`apply`) | `part`, `modifier`, `index`, `dryRun` |
| `model.sculpt` | да | `model`, `sculpt` | `part`, `dryRun` |
| `model.remesh` | да | `model` | `part`, `mergeParts`, `voxelSize`, `smoothUnionK`, `smoothIterations`, `projectToSource`, `maxGridRes`, `dryRun` |
| `model.boolean` | да | `model`, `cutterPart`, `mode` | `part`, `quadrangulate`, `removeCutter`, `dryRun` |
| `model.uv` | да | `model`, `action` (`auto_seams`\|`unwrap`\|`pack`\|`check`) | `part`, `method`, `angleDeg`, `marginPx`, `atlasSize`, `dryRun` |
| `model.bake` | да | `model`, `lowPart`, `highPart` | `maps`, `outDir`, `stem`, `width`, `height`, `cageOffset`, `maxRayDist`, `paddingPx`, `aoSamples`, `aoRadius`, `embed`, `writeMeta`, `dryRun` |
| `model.lod` | да | `model` | `part`, `ratios` (`[0.5, 0.25, 0.1]`), `dryRun` |
| `model.rig` | да | `model`, `action` (`template`\|`add_bone`\|`mirror_bones`\|`auto_skin`\|`paint_weight`\|`mirror_weights`\|`split_morph_lr`) | `part`, `args`, `dryRun` |
| `model.describe` | нет | `model` | `evaluated` (`true`) |
| `model.schema` | нет | — | — |
| `model.validate_recipe` | нет | `recipe` | — |
| `model.explain` | нет | `model`, `opts` | — |
| `model.repair` | да | `model`, `repair` | `out`, `opts`, `checks`, `apply` (`false`), `dryRun` |
| `model.calibrate` | нет | `model`, `opts` | — |
| `model.fit` | да | `model`, `opts` | `out`, `apply` (`false`), `includeStep`, `dryRun` |
| `model.inspect` | нет | `model` | `part`, `opts` |
| `model.measure` | нет | `model`, `measures` | `evaluated` (`true`) |
| `model.diff` | нет | `model`, `other` | `out`, `scaleM`, `opts` |
| `model.preview` | нет | `model`, `steps`, `out` | `opts`, `checks` |
| `model.check` | нет | `model` | `part`, `opts` |
| `model.sheet` | нет | `model`, `out` | `opts` |
| `model.export` | да | `model`, `out` | `map`, `material` (`0`), `dryRun` |
| `model.pack` | да | `model`, `out` | `opts`, `dryRun` |
| `model.optimize` | да | `model`, `out` | `opts`, `dryRun` |
| `model.pbr_sheet` | нет (`Editor`) | `model`, `out` | `tileSize` (`512`), `opts` |

### Как работают мосты `editor.model.*` (для C# API)

Внутри `zengine-editor-scripting/src/editor_scripting.rs` зарегистрированы внутренние сервисы `Native.EditorStringOnce(...)` (не предназначены для прямого вызова пользователями, лежат в основе `ZEngine.Modeling`):
- `editor.model.call` — проксирует любой метод `model.*` напрямую через `zengine_remote::ops::model::run`.
- `editor.model.session.new` / `open` / `step` / `check` / `describe` / `sheet` / `save` / `export` / `close` — управляют живыми объектами `ModelDocument` в памяти редактора (таблица `MODEL_SESSIONS`).
