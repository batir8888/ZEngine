# Форма, топология, процедурная генерация и C# API

## От силуэта к сетке

Разложи предмет на непрерывные поверхности и отдельные функциональные детали. Например, у чайника корпус с горловиной должен иметь правдоподобный внутренний объём, носик — переход в корпус и отверстие, ручка — свободный просвет, крышка — посадочное место. Проверь эти отношения в `clay` спереди, сбоку и сверху до нанесения орнамента. По виду снизу проверь опору. Для игры оцени читаемость с игровой дистанции.

Файл рецепта содержит `name`, массив `materials` и последовательность `steps`. Индексы материалов начинаются с нуля. В шагах явно указывай `part`, когда деталей несколько.

| Задача | Как строить |
|---|---|
| Базовые примитивы | `new_part` с `primitive.kind`: `cube`, `quadsphere` (100% квады), `uv_sphere`, `cylinder`, `cone`, `plane`, `torus`, `circle`, `profile`. Режимы торцов `CapMode`: `strip`, `ngon`, `fan`, `open` |
| Тело вращения | `lathe` вращает пары `[радиус,Y]` вокруг Y. Радиусы положительны. В [вазе](../assets/vase.json) профиль идёт от опоры вверх по внешней стенке и возвращается по внутренней. `caps:true` закрывает обе стороны дна. Для кольца `closed:true` замыкает сам профиль и исключает `caps` |
| Корпус, рукоять, изогнутый отросток | `new_part` с `primitive.kind:"sweep"`. Сечения содержат `center` и два полуразмера `radii`. `exponent:2` даёт эллипс, 5–8 скруглённый прямоугольник. Ставь дополнительные сечения в местах смены кривизны. Проверь заломы на внутреннем радиусе изгиба |
| Точная механика | Задай `sketch` с габаритами и ограничениями, затем `boolean_stack` с именованными инструментами. Проведи вычитающий инструмент через всю толщину детали с запасом. Проверь просвет в двух ракурсах и дай видимым рёбрам фаску под масштаб предмета. См. [bracket.json](../../../../docs/modeling/bracket.json) и [сборки](assemblies.md) |
| Органическая форма | В `volume.shapes` сначала задай `ellipsoid`, затем `limb` с точками `[x,y,z,радиус]` и `blend` для перехода. `symmetry:"x"` дублирует парные части. Выемки вырезай `mode:"subtract"`. Поперёк тонкой части нужно несколько ячеек сетки. `resolution` задаётся по длинной стороне от 16 до 256. Проверь зазоры и петли после ремеша |

### Сечения `sweep`

Каждое сечение содержит `center:[x,y,z]`, два положительных полуразмера `radii:[rx,ry]`, необязательные `twist_deg` и показатель суперэллипса `exponent` (1–32: 1 — ромб, 2 — эллипс, 5–8 — скруглённый прямоугольник). `width_axis` задаёт начальное направление ширины, далее ориентация переносится по кривой.

- Число вершин кольца `segments` от 3 до 512 (для квад-торцов — чётное). При `steps:1` сечения соединяются напрямую, при 2–64 центр интерполируется по Катмуллу — Рому. Избегайте разворота на 180° и радиусов шире изгиба.
- Метка `tag` выделяет вершины кольца и полосу граней **до следующего** сечения. Торцы имеют метки `cap_start` и `cap_end`, для них доступны `strip`, `ngon`, `fan`, `open`. Боковая полоса и торцы сразу получают раздельные UV.

```json
[
  {"op":"new_part","name":"Case","primitive":{"kind":"sweep","segments":32,"sections":[
    {"center":[0,0,-0.032],"radii":[0.071,0.042],"exponent":5,"tag":"rim"},
    {"center":[0,0,-0.026],"radii":[0.077,0.048],"exponent":5},
    {"center":[0,0,0.026],"radii":[0.077,0.048],"exponent":5},
    {"center":[0,0,0.032],"radii":[0.071,0.042],"exponent":5}
  ]}},
  {"op":"set_material","part":"Case","faces":{"tag":"rim","expect":32},"material":1}
]
```

### Объём `volume` (SDF + Surface Nets)

Формы `shapes` обрабатываются по порядку: сначала основной объём, затем `mode` со значениями `union`, `subtract` или `intersect`. `blend` задаёт ширину плавного перехода в локальных единицах, `symmetry` (`"x"`, `"y"`, `"z"`) дублирует парные части. Грани получают индекс `material` и метку `tag` определяющей формы, вершины тоже получают метки.

| Форма | Параметры |
|---|---|
| `ellipsoid` | `center`, три полуоси `radii`, углы `rotation_deg` |
| `box` | `center`, полные размеры `size`, радиус `rounding`, углы `rotation_deg` |
| `limb` | `points` из двух и более точек `[x,y,z,радиус]` |

`resolution` — разрешение сетки по длинной стороне от 16 до 256 (по умолчанию 80). После извлечения поверхности выполняется `smooth_iterations` (0–32). Перед покраской добавьте `uv_unwrap`, например с `method:"box"`.

### Связная сетка и селекторы

Развивай сетку через `inset`, `extrude`, `extrude_along`, `extrude_edges`, `loop_cut`, `slice`, `knife`, `grid`, `slide`, `connect`, `bridge`, `bridge_faces`, `lattice`, `mesh_deform`, `loft`. Перед операцией проверяй выбор по `tag`, `facing`, координатам или `outer:true` для отсечения стенок полости. `expect` ловит неожиданное число выбранных элементов. Диапазон `y` проверяется по центрам граней — в вазе он может захватить внутренний ряд или торцевую грань, если высота дна попала в интервал. После изменения профиля пересмотри границы и `expect`. Проверяй теги через `sheet --highlight rim`.

## Скульптинг, многоуровневая детализация и `displace`

В `model describe --raw` смотри локальную сетку детали. Масштаб и смещение влияют на мировые габариты в `model check`. Заверши топологию до `multires`.

### Рельеф `relief`

Кисть `relief` смещает вершины по нормали на `height` (отрицательное значение создаёт бороздку). Каждый мазок воздействует на вершину один раз, включая область перекрытия зеркальных копий. Доступны `radii`, `pressure` (0–1), `hardness` (0–1), `falloff` (`smooth`, `sharp`, `sphere`, `linear`), `symmetry`, `facing` и `distance:"surface"`. Подробности параметров покраски и `distance:"surface"` — в [texturing.md](texturing.md).

```json
{"op":"sculpt","part":"Newt","brush":"relief","points":[[0.22,0.47,-0.13],[0.21,0.48,0.11],[0.16,0.45,0.42]],
 "radius":0.14,"radii":[0.09,0.14,0.08],"pressure":[0.15,1,0.1],"height":0.047,"symmetry":"x","facing":[0,1,0]}
```

### Кисти формы (`brush:"shape"`)

Доступны `elastic`, `snake_hook`, `smear`, `boundary` (`direction` задаёт смещение в метрах), `pose` (направление вектора — ось, длина — угол в градусах вокруг первой точки мазка), `slide_relax` (перераспределение в касательной плоскости), `draw_sharp`, `clay_strips` и `layer` (поднимает поверхность до плоскости, смещённой от начала мазка на `direction`).

```json
{"op":"sculpt","part":"Sleeve","brush":"shape","kind":"slide_relax",
 "points":[[0.2,0.9,0.1],[0.2,0.8,0.11]],"radius":0.05,"distance":"surface",
 "pressure":[1,0.5],"strength":0.6,"lock_boundary":true}
```

Для `detail` с полем `max_edge` локально повышайте плотность до создания уровней `multires`. Кисть `warp` для правки силуэта и морфов описана в [reference.md](reference.md).

### Многоуровневый `multires` и локальное подразделение (`M-51`)

Операция `multires` добавляет в начало стека модификаторов уровни Catmull–Clark. Уровень 0 — основа; старшие уровни хранят смещения в локальных касательных кадрах и следуют за крупными деформациями базы. На деталь — от 1 до 6 уровней (с `region` — до 8 уровней) при лимите 2 млн итоговых граней.

```json
[
  {"op":"multires","levels":3},
  {"op":"multires","level":3,"sculpt":{"brush":"relief","distance":"surface","points":[[0,0,-0.5]],"height":0.012,"radius":0.06}},
  {"op":"multires","level":0,"sculpt":{"brush":"grab","center":[0,0,-0.5],"offset":[0,0.07,0],"radius":0.5}}
]
```

Независимые слои и локальное подразделение `region` (`FaceQuery`, без T-стыков и разрывов с переносом UV, весов рига и морфов):

```json
[
  {"op":"multires","part":"Clay","levels":4,"region":{"tag":"face"}},
  {"op":"multires","part":"Clay","level":4,"layer":"pores",
   "sculpt":{"brush":"detail","points":[[0.0,0.0,1.0]],"radius":0.2,"height":0.02}}
]
```

- Без `level` в `multires.sculpt` редактируется самый детальный уровень; отдельная операция `sculpt` редактирует основу. Морфы создавай на уровне 0.
- `{"op":"multires","level":2,"clear_level":true}` очищает только уровень 2. Поле `weight` регулирует вес отдельного `layer`.
- `model sheet --level N` показывает указанный уровень, `--raw` отключает все модификаторы. В `model describe` поле `detailVertices` считает вершины с сохранёнными смещениями.
- Для смены топологии основы примени `apply_modifiers` на копии. При экспорте GLB вычисляется самый детальный уровень, исходный `.zmodel` остаётся редактируемым.

### Перенос карты высоты в геометрию

`paint.channel:"height"` сама сетку не меняет. Операция `displace` сдвигает вершины вдоль нормалей на `(height - midlevel) * strength` один раз за шаг (повторения суммируются, швы UV усредняются, значения квантованы до 8 бит). Для воспроизведения рельефа в сторонних программах запускай `displace` до экспорта GLB.

```json
{"op":"displace","material":0,"level":3,"strength":0.04,"midlevel":0.5}
```

## Кривые Безье (`M-53`) и квад-ретопология (`M-52`)

Документ `.zmodel` хранит именованные кривые Безье (`curves[]`, наборы открытых или замкнутых сплайнов с типами ручек `free`, `aligned`, `vector`, `auto`). Доступны `curve`, `curve_edit` (`insert`, `delete_point`, `move_point`, `set_handle`, `join`, `split`, `reverse`, `transform`, плоский `offset`) и `curve_to_mesh` (круглая или прямоугольная трубка с RMF-кадрами):

```json
[
  {"op":"curve","name":"Rail","splines":[{"points":[
    {"co":[0,0,0],"handle_type":"auto"},
    {"co":[0.5,0.4,0],"handle_type":"auto"},
    {"co":[1.0,0.0,0.3],"handle_type":"auto"}
  ]}]},
  {"op":"curve_edit","curve":"Rail","action":"insert","spline":0,"segment":0,"t":0.5},
  {"op":"curve_to_mesh","curve":"Rail","part":"Tube","radius":0.04,"segments":16,"caps":true}
]
```

Операция `quad_remesh` перестраивает деталь в четырёхугольную сетку по 4-RoSy полю кривизны с учётом острых рёбер (`sharp_angle_deg`, по умолчанию `30.0`) и направляющих `guides` (ломаные или имена кривых M-53). На открытых поверхностях границы и отверстия остаются на месте, поэтому длина ребра `target_edge` приблизительная. Для открытой сетки действует бюджет в 500 000 квадов. Оба канала UV, веса рига и морфы переносятся проекцией на исходную поверхность. После операции проверьте швы и позы. Модификатор `multires` перед перестроением нужно запечь или удалить.

```json
{"op":"quad_remesh","part":"Body","target_edge":0.12,"sharp_angle_deg":30.0,"guides":["Rail"],"iterations":10,"smooth":0.35}
```

## Процедурное моделирование (`M-54–M-61`)

Все операции реализованы в `zengine-model` и доступны в рецептах и схеме (`zengine model schema`):

| Задача | Модуль / операция | Возможности |
|---|---|---|
| Граф геометрии (`M-54`) | `geo_graph.rs` / `geo_graph` | Компактный JSON-граф генерации, преобразований, фильтрации, булевых операций, объединения и scatter |
| Поля (`M-55`) | `fields.rs` / `field` | Поля по расстоянию, высоте, кривизне, нормалям, текстурам и 3D FBM-шуму |
| Рассадка (`M-56`) | `scatter.rs` / `scatter` | Распределение экземпляров по поверхности с полями плотности/масштаба, ориентацией по нормали, отступом от границ и `min_spacing` |
| Панелизация (`M-57`) | `panelize.rs` / `panelize` | Деление поверхности на панели со стыками, канавками, рамками и тегами |
| Архитектура (`M-58`) | `arch.rs` / `architecture` | Стены по 2D-плану, этажи, карнизы фасадов, проёмы (`door`/`window`), лестницы с перилами и крыши (`flat`/`gable`/`hip`/`shed`) |
| Растительность (`M-59`) | `foliage.rs` / `foliage` | Пресеты `deciduous`, `spruce`, `pine`, ветвление, изгиб, стволы, корни, листья, сезоны (`spring`/`summer`/`autumn`/`winter`) и автоматические LOD |
| Трассы (`M-60`) | `routing.rs` / `route_cable` | Провода, кабели (с провисанием) и трубы (с коленами) с обходом препятствий по `TriBvh` и креплениями |
| Повреждения (`M-61`) | `damage.rs` / `damage` | Сколы на острых рёбрах, трещины, вмятины и разлом на осколки/разрушенные варианты |

## Запекание, LOD и подготовка игровых ассетов (`M-84`, `M-89–M-96`, `M-111`)

Для `volume` сначала выполни развёртку: `& $z -p $project model uv $model unwrap --part Body --method box --json`, проверь `model uv $model check --part Body` и `sheet --mode uv_checker`.

Пример запекания и LOD для частей `Low` и `High`:

```powershell
& $z -p $project model bake $model --low Low --high High --map normal --map ambient_occlusion --out-dir "$out/maps" --embed --json
& $z -p $project model lod $model --part Low --ratio 0.5 --ratio 0.25 --json
& $z -p $project model pack $model "$project/Assets/PropPacked.glb" --opts '{"max_draw_calls":2,"atlas_size":1024}' --json
& $z -p $project model optimize $model "$project/Assets/PropOpt.glb" --opts '{"max_tris":5000,"max_texture_size":1024}' --json
```

Дополнительные инструменты game-ready пайплайна:
- **Упаковка (`M-111`, `pack.rs` / `pack_asset` / `model pack`):** сборка в бюджет `max_draw_calls`/`max_atlases` с контролем texel density, AO и LOD.
- **Оптимизация (`M-84`, `optimize.rs` / `optimize` / `model optimize`):** укладка под бюджет полигонов и текстур с контролем погрешности (`TriBvh`).
- **Коллайдеры (`M-89`, `colliders.rs`):** `box`, `capsule`, `convex_hull`, составные коллайдеры и выпуклая декомпозиция.
- **Сокеты и центр (`M-90`, `M-91`, `sockets.rs`):** `add_socket` (`grip`/`seat`/`accessory`/`mechanism`/`custom`) и `set_pivot` (`center_of_mass`, `base_center`, `rotation_axis`, `contact_point`).
- **Префабы и модульность (`M-92`, `M-93`, `prefab_export.rs`):** сборка `.prefab` JSON из модели с иерархией, материалами, коллайдерами, LOD и сокетами; `check_modular_kit` (сетка и стыкуемость).
- **Импосторы и окружение (`M-94`, `M-96`, `impostor.rs`):** `bake_impostor` (многовидовой атлас и биллборд-LOD) и `check_in_environment` (оценка силуэта, масштаба, PBR и читаемости с игровой камеры).
- **Платформы (`M-95`, `optimize.rs`):** `build_platform_variant` с профилями `desktop`, `web`, `mobile`.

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

Покраска, `--pick` и связка `multires` + `height` + `displace` из C#:

```csharp
using var newt = ModelSession.Open("Assets/Newt.zmodel");
newt.Paint([new { name = "Cheeks", strokes = new[] {
    new { points = new[] { new[] { 0.52f, 0.322f, -1.062f } }, radius = 0.06f,
          symmetry = "x", color = new[] { 255, 145, 108 } }
} }], size: 1024, part: "Newt");
using var preview = newt.RenderSheet("Temp/cheeks.png",
    new { mode = "color", wireframe = false, picks = new[] { new[] { 256, 256 } } });
newt.Save("Assets/NewtPainted.zmodel");

using var model = ModelSession.Create("SurfaceSample",
    new { kind = "plane", width = 2, depth = 2, segs_x = 4, segs_z = 4 });
model.Multires(levels: 2);
model.PaintMap("height", [new { strokes = new[] {
    new { value = 1f, points = new[] { new[] { 0f, 0f, 0f } }, radius = 0.4f, distance = "surface" }
} }], size: 128);
model.Displace(0.25f, level: 2);
model.Multires(level: 0, sculpt: new { brush = "grab", center = new[] { 0, 0, 0 },
    radius = 1f, offset = new[] { 0f, 0.12f, 0f } });
model.Save("Assets/SurfaceSample.zmodel");
using var map = ModelTools.ExportMap("Assets/SurfaceSample.zmodel", "Temp/SampleHeight.png", "height");
```

Эталонные рецепты в дереве движка (`docs/modeling/`): `camera.json` (сечения и покраска), `newt.json` (объём), `medallion.json` (перенос высоты в геометрию), `folds.json` (расстояние по поверхности на складках).
