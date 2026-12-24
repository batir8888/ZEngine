# Покраска, кисти, стек слоёв и генеративные материалы

Полное руководство по текстурированию в `zengine-model`: базовые `paint`/`project_paint`/`pbr_paint`, расстановка отпечатков (`M-97`), ресурсы кистей `.zbrush.json` (`M-98–M-101`), редактируемый стек материалов (`M-62`), пути/каналы/маски/ретушь/3D+UV/конструктор/скорость (`M-102–M-108`) и процедурные текстуры/умные материалы/проекции/trim sheets/UV/нормали по фото/библиотека (`M-63–M-69`).

Замеры производительности 1К/2К/4К — в `docs/bench-log/2026-12.md`. Эталонные примеры в `docs/modeling/`: `brush-tip.json`, `stitch.json`, `camera.json`, `newt.json`, `medallion.json`, `folds.json`.

## 1. Базовая покраска, каналы и `distance:"surface"`

- Покраска требует неперекрывающихся UV в диапазоне 0–1 (развёртка до покраски). Карта квадратная (`size` 16–4096, `padding` 0–32 px).
- Без `base` продолжается существующая встроенная RGB-карта того же размера (новая начинается с белого); явный `base:[r,g,b]` перезаливает фон. Для общего материала создаётся копия — используй новый индекс `details.material`.
- Цвета мазков задаются в sRGB 0–255; карта умножается на `base_color` материала (для точной палитры ставь белый материал).
- Слои поддерживают вложенные `layers`, `clip` (имя более раннего слоя той же группы), `opacity` (слоя и мазка), `mask_tag` граней и режимы смешивания `normal`, `multiply`, `screen`, `overlay`.
- По умолчанию `distance:"spatial"` измеряет расстояние в пространстве детали; для губ, век, одежды и соседних складок выбирай `distance:"surface"` (поиск кратчайшего пути по смежным граням через UV-швы).
- Для `paint`/`project_paint`/`pbr_paint` в режиме `project_paint` координаты задаются в пикселях плитки `[x,y,0]`, `radius` в пикселях; поддерживается `frame.stencil` (`rect`, `angle_deg`, `alpha` до 2048×2048). В `project_paint` нельзя задавать симметрию, `facing` и геодезическое расстояние.

| Канал (`channel`) | Значение мазка | Хранение |
|---|---|---|
| `albedo` | `color:[r,g,b]` sRGB 0–255 | Базовый цвет |
| `normal` | `normal:[x,y,z]` касательный (`z ≥ 0`) или RGB `color` | Нормализованный вектор, фон `[128,128,255]` |
| `roughness` | `value` 0–1 (гладкий → матовый) | Канал G в metallic-roughness (R и B сохраняются) |
| `metallic` | `value` 0–1 | Канал B в metallic-roughness (R и G сохраняются) |
| `occlusion` | `value` 0–1 | Канал R карты окклюзии |
| `emissive` | `color:[r,g,b]` sRGB 0–255 | Карта свечения с множителем материала |
| `height` | `value` 0–1 (нейтральный `0.5`) | Серая RGB-карта; в GLB индекс записан в `material.extras.zengineHeightTexture.index` |

- `paint` по умолчанию рисует на самом детальном уровне `multires` до остальных модификаторов (для точек с основы укажи `level:0`). `base_value` задаёт фон скалярной карты.
- Просмотр: `--mode color`, `--mode normal_map`, `--mode roughness`, `--mode height` (`normals` — диагностика геометрии). Экспорт: `model export Model.zmodel map.png --map normal|roughness|metallic|height --material 0`.
- `project_paint` с градиентом, `clip`, `mix` и `blur`:

```json
{"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":256},
 "paint":{"size":512,"layers":[
  {"name":"Stripe","strokes":[{"tool":"gradient","points":[[45,120,0],[211,120,0]],"color":[35,80,183],"end_color":[251,160,63],"radius":28,"hardness":1}]},
  {"clip":"Stripe","opacity":0.65,"layers":[
   {"strokes":[{"tool":"mix","color":[233,195,54],"pickup":0.4,"points":[[112,100,0],[142,134,0]],"radius":23}]},
   {"strokes":[{"tool":"blur","sigma":1.2,"points":[[121,123,0]],"radius":30}]}]}
 ]}}
```

- Одновременная запись до 7 каналов (`pbr_paint`, атомарно):

```json
{"op":"pbr_paint","part":"Panel","size":512,"points":[[0,0,0],[0.2,0.12,0]],"radius":0.08,
 "albedo":[175,94,34],"roughness":0.38,"metallic":0.76,"normal":[0.05,0.1,1],
 "height":0.57,"occlusion":0.91,"emissive":[8,2,0]}
```

- Инструменты мазка: `brush`, `gradient` (`end_color` / `end_value`), `clone` (`source`, `clone_aligned`), `smudge`, `mix` (`pickup`), `blur` (`sigma`), `sharpen`, `invert`, `desaturate`, а также ретушь `M-105`: `erase`, `restore`, `dodge`, `burn`, `hue_sat`, `heal` (подгонка тона по локальному среднему).

## 2. Расстановка отпечатков `stroke` (`M-97`)

Указывай объект `stroke` в `layers[].strokes[]` операций `paint`/`project_paint` или на верхнем уровне `pbr_paint`. Лимит — 65 536 отпечатков.

| Пример `stroke` | Результат |
|---|---|
| `{"mode":"single","angle_deg":30}` | Один отпечаток в начале пути с поворотом на 30° |
| `{"mode":"repeat","step_px":24}` | Отпечатки с шагом в пикселях кадра проекции |
| `{"mode":"repeat","step_mm":3,"orientation":"tangent"}` | Шов с шагом 3 мм в локальных координатах; ось X следует касательной |
| `{"mode":"continuous","aspect":0.4}` | Плотная линия (интервал 0.025 диаметра), сжатая по второй оси до 40% |
| `{"mode":"spray","seed":44,"step_diameter":0.2,"scatter":0.7,"flow":0.3,"accumulate":true}` | Воспроизводимое распыление с накоплением |

Для `repeat` задай ровно один шаг: `step_px` (в кадре), `step_m`/`step_mm` (на модели) или `step_diameter` (доля диаметра). В `spray` по умолчанию шаг 0.1 диаметра, разброс 1 радиус, `seed:0`. При `accumulate:true` каждый отпечаток покрывает долю оставшегося участка, `opacity` применяется один раз ко всему мазку.

## 3. Кисть как ресурс `.zbrush.json` (`M-98`)

```json
{
  "version": 1,
  "name": "Linen stitch",
  "tip": {"source":"Assets/Brushes/Thread.png", "channel":"alpha", "trim":true},
  "stroke": {"mode":"repeat", "step_mm":3, "orientation":"tangent", "aspect":0.35, "seed":1701},
  "channels": {"albedo":[232,198,142], "roughness":0.72, "height":0.74},
  "variants": {"dark":{"channels":{"albedo":[93,54,30]},"stroke":{"step_mm":4}}},
  "tags": ["fabric","seam"]
}
```

В `tip` подходят ссылка на PNG, встроенная форма (`solid`, `ring`, `scales`, `pores`, `weave`, `star`, `flutes`) или прямоугольная матрица яркости до 2048×2048. Применение в `pbr_paint` (приоритет: базовые значения → вариант → параметры мазка → динамика в точке; `null` отключает канал):

```json
{
  "op":"pbr_paint", "part":"Panel", "radius":0.0017,
  "points":[[-0.04,0,0],[0.04,0,0]],
  "brush":{"source":"Assets/Brushes/Linen.zbrush.json","variant":"dark"},
  "stroke":{"step_mm":3.5,"seed":97}, "albedo":[67,139,145]
}
```

Без варианта достаточно `"brush":"Assets/Brushes/Linen.zbrush.json"` или `"brush":"builtin:stitch"`.

- В `.zmodel` сохраняются настройки, версия, `seed` и CRC32 исходников; одинаковые маски хранятся один раз в `brush_masks` (лимит 256 МиБ на документ). Открытие/отмена/повтор не читают внешние файлы. Храни авторские кисти вне `Resources` и `StreamingAssets`.
- Для импортированной модели без рецепта создай контрольную точку истории перед покраской.
- Поиск и обновление ссылок на кисть:

```powershell
$brush = 'Assets/Brushes/Linen.zbrush.json'
& $z -p $project model brush users $brush --json
& $z -p $project model brush update $brush --opts '{"model":"Assets/Panel.zmodel"}' --out "$project/BeforeAfter.png"
& $z -p $project model brush update $brush --opts '{"model":"Assets/Panel.zmodel","apply":true}'
```

## 4. Создание, импорт, захват и проба кистей (`M-99`)

Входной PNG до 8192×8192, итоговая маска до 2048×2048. Порядок обработки: `rect` → `channel` (`auto`, `alpha`, `luminance`, `red`, `green`, `blue`) → `levels` (0–255) → `invert` → `threshold` (0–255) → `trim` → `center` (0–1).

```powershell
$brush = 'Assets/Brushes/Mark.zbrush.json'
& $z -p $project model brush import .\Mark.png --out $brush --opts '{"channel":"alpha","levels":[20,230],"trim":true,"name":"Mark","stroke":{"mode":"repeat","step_diameter":1.1}}'
& $z -p $project model brush inspect $brush --out "$project/Tip.png"
& $z -p $project model brush preview $brush --opts '{"path":"curve","surface":"sphere","size":512}' --out "$project/Sphere.png"
& $z -p $project model brush export $brush --out "$project/Portable.zbrush.json"
& $z -p $project model brush capture $model --opts '{"map":"albedo","rect":[158,64,18,56],"channel":"red","levels":[60,220],"trim":true}' --out Assets/Brushes/Sample.zbrush.json
& $z -p $project model brush capture $model --opts '{"part":"Belt","view":"front","size":512,"trim":true}' --out Assets/Brushes/Silhouette.zbrush.json
```

`create` принимает JSON с матрицей напрямую; `export --opts '{"variant":"dark"}'` экспортирует один вариант. `preview` рисует на плоскости/сфере 100 мм или копии модели (`path`: `dot`, `line`, `curve`, `points`). Все команды поддерживают `--dry-run`.

## 5. Динамика мазка (`M-100`)

Задаётся в `stroke.dynamics` (`pressure` и `radii` рядом с `points`; массивы `time_s`, `tilt_deg` 0–90°, `rotation_deg` — по значению на точку; в `spray` можно заменить шаг по длине на `step_s`).

- `input`: `pressure`, `tilt`, `rotation`, `speed`, `time`, `length`, `progress`.
- `target`: `size`, `aspect`, `flow` (множители), `angle` (град.), `scatter` (радиусы), `color` (доля `dynamics.color` 0–1 в альбедо/свечении).
- До 32 кривых по 1–256 пар (линейная интерполяция). `taper:[start,end]` сужает концы, `stabilize` сглаживает путь с сохранением краёв.

```json
{
  "points":[[24,64,0],[64,64,0],[104,64,0]],
  "radius":10, "hardness":0.9, "pressure":[0.5,1,0.7],
  "color":[230,120,40], "opacity":0.9, "stabilize":0.2,
  "stroke":{
    "mode":"continuous", "flow":0.8, "aspect":0.6,
    "dynamics":{
      "taper":[0.15,0.15], "color":[40,100,230],
      "time_s":[0,0.5,1], "rotation_deg":[0,45,90],
      "curves":[
        {"input":"pressure","target":"size","points":[[0,0.3],[1,1.3]]},
        {"input":"rotation","target":"angle","points":[[0,0],[90,90]]},
        {"input":"time","target":"color","points":[[0,0],[1,1]]}
      ]
    }
  }
}
```

## 6. Библиотека встроенных кистей и шаблон C# (`M-101`)

```powershell
& $z -p $project model brush list --out "$project/Brushes.png" --json
& $z -p $project model brush list --opts '{"query":"stitch","tag":"fabric","channel":"height"}' --json
& $z -p $project model brush export builtin:stitch --out Assets/Brushes/Thread.zbrush.json
```

| Группа | Идентификаторы после `builtin:` |
|---|---|
| Основные | `hard_round`, `soft_round`, `flat` |
| Рисунок и живопись | `pencil`, `dry_bristle`, `airbrush` |
| Поверхности | `pores`, `stitch`, `scratch`, `paint_chip`, `splatter`, `rivet` |

```csharp
var mask = new byte[][] {
    new byte[] { 0, 0, 50, 60, 60, 60, 50, 0, 0 },
    new byte[] { 0, 230, 255, 255, 255, 255, 255, 230, 0 },
    new byte[] { 0, 0, 50, 60, 60, 60, 50, 0, 0 }
};
var file = "Assets/Brushes/Custom.zbrush.json";
using var brush = ModelTools.CreateBrush(file, "Thread", mask,
    new { mode = "repeat", step_mm = 8f, orientation = "tangent", seed = 814, aspect = 0.4f },
    new { albedo = new[] { 224, 142, 64 }, height = 0.77f, roughness = 0.54f },
    new[] { "seam" });
using var session = ModelSession.Create("Strap",
    new { kind = "plane", width = 0.1f, depth = 0.04f, segs_x = 16, segs_z = 4 });
session.Step(new {
    op = "pbr_paint", part = "Body", brush = file, size = 256, radius = 0.0044f,
    points = new float[][] { new float[] { -0.04f, 0f, 0f }, new float[] { 0.04f, 0f, 0f } }
});
session.Save("Assets/CSharpStrap.zmodel");
session.ExportGlb("Assets/CSharpStrap.glb");
```

Пробный мазок: `ModelTools.Brush("preview", file, "Test.png", new { surface = "sphere" })`.

## 7. Редактируемый стек материалов (`M-62`)

Каждый материал в `.zmodel` хранит стек `layers`: `fill`, `paint`, `group`, `filter` (`levels`, `hsl`, `blur`, `sharpen`, `invert`, `desaturate`) и `LayerMask`. Операция `material_layer` поддерживает `add`, `remove`, `reorder`, `set`, `duplicate`, `paint`, `mask_paint`, `rebake`, `compare_layer` и интегрирована с историей.

```json
[
  {"op":"material_layer","part":"Panel","size":512,"action":"add",
   "layer":{"name":"Metal","kind":"fill","albedo":[185,190,195],"metallic":0.95,"roughness":0.25}},
  {"op":"material_layer","part":"Panel","size":512,"action":"add",
   "layer":{"name":"Enamel","kind":"fill","albedo":[200,30,30],"metallic":0.0,"roughness":0.15}},
  {"op":"material_layer","part":"Panel","size":512,"action":"mask_paint","name":"Enamel",
   "stroke":{"points":[[0.0,0.0,0.0]],"radius":0.2,"hardness":1.0,"value":0.0}}
]
```

## 8. Расширенные инструменты покраски (`M-102–M-108`)

- **Линии и узоры (`M-102`, `paint_path.rs` / `paint_path`):** источники `curve`, `polyline`, `edges`, `seams`, `edge_tag`, `face_border`, параллельные смещения `offsets`; режимы `chain` (равномерный шаг без дублирования начала на замкнутом контуре), `ribbon`, `stretch`.
- **Материальные кисти (`M-103`):** поканальные настройки `channel_opts` (сила, инверсия, смешивание, блокировка, своя альфа-маска), поворот касательных нормалей с углом отпечатка, генерация нормалей из высоты `height_to_normal_scale` (Собель) и раздельное редактирование прозрачности `alpha_value` в `pbr_paint`.
- **Маски и заливка (`M-104`):** `MaskSelector` (`color` с `contiguous_seed`, `connected` для изоляции соприкасающихся оболочек, `faces`, `material`, `uv_island`, `stencil`), режимы кисти маски `MaskMode` (`add`/`subtract`/`restore`/`replace`), морфология и растушёвка (`expand_px`/`shrink_px`/`feather_px`).
- **Ретушь (`M-105`):** `erase` (включая `LayerStroke::erase`), `restore`, `dodge`, `burn`, `hue_sat`, `heal` (подгонка тона), `clone_aligned` (фиксированный / смещаемый источник).
- **Бесшовная покраска в 3D и UV (`M-106`):** `PaintSpace` (`surface`/`uv`) в `paint` и `pbr_paint`, радиальная симметрия `RadialSymmetry`, диагностика `diagnose_uv_paint` (швы, растяжение, перекрытия/зеркальные острова, поля под mip-уровни).
- **Конструктор кистей (`M-107`, `brush_builder.rs` / `build_brush`):** комбинация масок (пересечение, вычитание, максимум, умножение), процедурное зерно (закреплённое или движущееся), палитры, последовательный/взвешенный выбор насадок, PBR-наборы и генерация C#-пресета.
- **Скорость (`M-108`):** 3D-AABB отсечение, разреженные буферы `WorkBuf::Sparse`, частичная дилатация, `PaintBatch` (быстрый `redo`, `edit_paint_revision`), отчёт `dirty_rect`.

## 9. Процедурные текстуры, проекции, trim sheets, UV и библиотека (`M-63–M-69`)

| Задача | Модуль / операция | Возможности |
|---|---|---|
| Процедурные текстуры (`M-63`) | `proc_tex.rs` / `proc_texture` | Бесшовные с физическим масштабом (`meters_per_tile`): `gradient`, `cellular`, `fbm_noise`, `wood`, `fabric`, `brick`, `stone` + генерация normal map |
| Умные материалы (`M-64`) | `smart_material.rs` / `smart_material` | Маски `dust`, `dirt`, `edge_wear`, `proximity` (`TriBvh`) с сохранением ручных исключений/добавлений |
| Проекции (`M-65`) | `projection.rs` / `project_texture` | Плоская, цилиндрическая, сферическая, трипланарная и многовидовая проекции с поворотом трафарета, проверкой видимости и предпросмотром швов |
| Trim sheets (`M-66`) | `trim_sheet.rs` / `trim_strip` | Атласы полос отделки, укладка по пути с физическим размером, митрированием углов, окончаниями и целочисленным замыканием UV |
| Операции UV (`M-67`) | `uv_ops.rs` / `uv_op` | Закрепление точек, сшивание, выпрямление, релаксация, выравнивание texel density, упаковка островов, перенос PBR-карт при смене UV с отчётом о пропусках |
| Нормали по фото (`M-68`) | `photo_normal.rs` / `photo_to_normal` | Воссоздание касательной карты нормалей 1:1 из фотографии/текстуры (фильтр Шарра + выравнивание освещённости) |
| Библиотека (`M-69`) | `library.rs` | Общий каталог кистей, масок, декалей, палитр и материалов с поиском, вариантами, проверкой зависимостей и переносом наборов в чистый проект |
