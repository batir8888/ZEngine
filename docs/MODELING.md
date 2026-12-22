# Инструменты 3D-моделирования для AI-агентов (`zengine-model`)

Подсистема процедурного и полигонального моделирования встроена в ZEngine (`rust/crates/zengine-model`) и позволяет AI-агентам и C#-скриптам создавать highpoly- и оптимизированные lowpoly-модели, пропсы, hard-surface детали и риггированных персонажей по референсам прямо внутри проекта.

[Моделирование по референсам и костюмы](MODELING-STUDIO.md) — экранные правки, сравнение силуэтов, трафареты, ткань, волосы, ретопология, IK и параметрические поверхности. Готовый пример — [парадный вымпел](modeling/pennant.json).

[Сценарии M-1–M-30](MODELING-WORKFLOWS.md) показывают весь путь от перетаскивания контура и выкройки до анимации, проверки контактов, атласа, семейства LOD и замера на GPU. Начните с [портрета](modeling/portrait.json), [одежды в движении](modeling/dynamics.json), [отделки подола](modeling/atelier.json) или [кронштейна](modeling/bracket.json).

[Калибровка и подгонка по маскам](MODELING-REFERENCES.md) показывают, как восстановить камеру, уточнить форму по нескольким ракурсам, проверить карту ошибок и достроить вторую половину детали.

[Сборки и сопряжения](MODELING-ASSEMBLIES.md) позволяют задавать размеры формулами и автоматически переставлять крепёж. В [примере кронштейна](modeling/bracket-assembly.json) сдвиг отверстия переносит винт и шайбу. Для проверки результата используйте [предпросмотр, измерения и историю](MODELING-REVIEW.md).

[Кисти и покраска](MODELING-TEXTURING-PLAN.md) охватывают библиотеку, собственные отпечатки из PNG, матриц и C#, динамику мазка и [пример строчки на ремне](modeling/stitch.json).

[Дорожная карта P1/P2](MODELING-ROADMAP.md) полностью реализована: процедурное моделирование (`field`, `geo_graph`, `scatter`, `panelize`, `architecture`, `foliage`, `route_cable`, `damage`), автоматическая квад-ретопология (`quad_remesh`), кривые Безье (`curve`, `curve_edit`, `curve_to_mesh`), локальное подразделение `multires`, редактируемый стек слоёв материалов (`material_layer`), кисти по путям (`paint_path`), процедурные текстуры/умные материалы/проекции/trim sheets/UV-операции/normal map по фото (`proc_texture`, `smart_material`, `project_texture`, `trim_strip`, `uv_op`, `photo_to_normal`, `build_brush`), упаковка и оптимизация игровых ассетов (`model pack`, `model optimize`), генераторы коллайдеров/сокетов/префабов/импосторов и автоматическая живая синхронизация `.zmodel` со сценой редактора.

## Архитектура и формат `.zmodel`

- **Полигональное ядро (`BMesh`):** radial-edge граф с квадами, треугольниками и n-гонами, угловыми UV0/UV1, флагами рёбер (`crease`, `sharp`, `seam`), слотами материалов, именованными тегами, весами скиннинга и морф-таргетами (blend shapes), которые автоматически интерполируются при топологических операциях.
- **Формат `.zmodel`:** регистрируется как `AssetType::Model`. Хранит части модели, стеки модификаторов, материалы, встроенные текстуры, скелет, клипы, настройки динамики, параметрические детали и опциональный декларативный JSON-рецепт. Тяжёлые сетки (>8192 вершин) автоматически сжимаются `deflate`.
- **Чистый плеер и веб-сборки:** `zengine-player` (Desktop и Web/Wasm) не линкует `zengine-model`. При сборке игры (`build_pipeline`) каждый `.zmodel` компилируется в компактный бинарный `.glb` (кэшируется в `Library/BuildModels/`) и пакуется в `game.pak` под тем же путём/GUID.
- **Живой редактор и синхронизация сцены:** все команды `zengine model ...` и C# API `ZEngine.Modeling` при открытом редакторе обновляют ассет через `AssetDatabase::invalidate_asset` и автоматически синхронизируют экземпляры `.zmodel` на сцене (`sync_model_instances`, `check_for_model_changes`) с сохранением `Transform` и пользовательских дочерних объектов. Инспектор `.zmodel` показывает сводку частей, материалов, слоёв, скелета и рецепта и содержит кнопки **Reload & Sync Scene** и **Export GLB**.

## Возможности ядра

| Область | Инструменты |
|---|---|
| Заготовки | `cube`, `quadsphere` (100% квады), `uv_sphere`, `cylinder`, `cone`, `plane`, `torus`, `circle`, `profile` |
| Семантический выбор | `facing` (с допуском), `outer` (отсев внутренних стенок полостей), `x`/`y`/`z`, `near`+`radius`, `extreme`, `boundary`, `sharp_deg`, `seam`, `tag`, `grow`/`shrink`, `edge_loop`, `edge_ring`, `boundary_loops`, строгая проверка `expect` |
| Edit Mode | `extrude`, `extrude_along` (по 3D-пути с parallel-transport фреймом, масштабом, скручиванием, `circle`, Catmull-Rom), `extrude_edges`, `inset`, `bevel` (сегменты + профиль), `loop_cut`, `slice`, `connect`, `subdivide`, `bridge`, `bridge_faces`, `cap` (`strip`/`ngon`/`fan`), `spin` (тело вращения), `move`/`scale`/`rotate`/`align` (с proportional falloff и симметрией), `circle`, `dissolve`, `merge_by_distance`, `collapse`, `halve`, `recalc_normals`, `triangulate`, `quadrangulate` |
| Модификаторы | `Mirror` (клиппинг + сварка), Catmull-Clark `Subdivision` (с semi-sharp `crease` и переносом UV/весов/морфов), `Solidify`, `Bevel`, `Array` (линейный/радиальный), `Decimate` (QEM), `WeightedNormals` |
| Скульпт и ретопология | `grab`, `inflate`, `smooth` (Taubin без усадки и Laplacian), `flatten`, `scrape`, `crease`, `pinch`, `clay`, непрерывные штрихи `stroke`, ось симметрии, маски по тегам и кривизне, локальная детализация, независимые слои, `shrinkwrap` поверх BVH, петли по анатомическим ориентирам и сшивка участков |
| Объём и CSG | **Voxel Remesh** (SDF + Surface Nets → 100%-квад manifold-база, плавное слияние `smooth_union_k`), **CSG Boolean** (`union`, `difference`, `intersection`) |
| Game-Ready | UV-швы (`auto_seams`), проекции (`box`, `planar`, `cylindrical`, `spherical`), конформная развёртка **LSCM** + упаковщик атласов с padding и texel density; QEM с контролем деформаций в позах, общий атлас персонажа, проверка стоимости LOD и запекание карт highpoly → lowpoly (`albedo`, `roughness`, `metallic`, `emissive`, `normal` MikkTSpace, `object_normal`, `ambient_occlusion`, `curvature`, `height`, `thickness`, `material_id`) с дилатацией краёв и генерацией `.meta` |
| Персонажи и риг | Шаблоны скелета (`humanoid`, `quadruped`, `chain`), зеркалирование костей `_L`↔`_R`, авто-скиннинг с проверкой видимости и Лапласовой диффузией весов, правка и зеркалирование весов, создание и L/R-разделение морф-таргетов, IK/FK, ограничения суставов, корректирующие формы, виземы и импорт редактируемых сеток из `.glb`/`.fbx` |
| Одежда и волосы | Плоские выкройки, складки, швы, оборки, вышивка, плетение и кружево. Пряди с редактируемым сечением, динамика в игре и направленные блики |
| Промышленные детали | Эскизы с ограничениями, NURBS, фаски с заданным профилем, редактируемые булевы операции, крепёж, декали и износ |
| Контроль качества и визуализация | `check` / `check_assembly` / `compare_snapshot` (manifold, дыры, нормали, бюджет треугольников, BVH `self_intersect`, `intersect`, `zfight`, `floating` с 3D-координатами проблем); быстрый CPU-рендерер листов видов (4+ вида, полигональная сетка, `clay`/`wireframe`/`normals`/`uv_checker`/`weights`, `highlight`, `focus`, плитки референсов, позы); GPU PBR-лист (`model pbr-sheet` / `--mode pbr`) |

## Работа через CLI (`zengine model`)

```sh
# 1. Сборка по декларативному рецепту с проверкой и листом видов
zengine model build Assets/Recipes/mug.json Assets/Models/Mug.zmodel --check --sheet Temp/mug_v1.png --json

# 2. Пошаговая правка и визуальная проверка с референсом
zengine model op Assets/Models/Mug.zmodel '{"op":"bevel","edges":{"sharp_deg":70},"width":0.003,"segments":2}' --json
zengine model sheet Assets/Models/Mug.zmodel Temp/mug_v2.png --ref ref_front.png --highlight handle --json
zengine model check Assets/Models/Mug.zmodel --json

# 3. UV, запекание highpoly -> lowpoly, LOD и экспорт в GLB
zengine model uv Assets/Models/Prop.zmodel unwrap --part Low --method lscm --json
zengine model bake Assets/Models/Prop.zmodel --low Low --high High --map normal --map ambient_occlusion --out-dir Assets/Textures --embed --json
zengine model lod Assets/Models/Prop.zmodel --part Low --ratio 0.5 --ratio 0.25 --json
zengine model export Assets/Models/Prop.zmodel Assets/Models/Prop.glb --json

# 4. Проверка в реальном PBR-рендерере редактора
zengine model pbr-sheet Assets/Models/Prop.zmodel Temp/prop_pbr.png --json

# 5. Упаковка под бюджет draw calls/атласов и оптимизация под полигоны/текстуры
zengine model pack Assets/Models/Prop.zmodel Assets/Models/PropPacked.glb --opts '{"max_draw_calls":2,"atlas_size":1024}' --json
zengine model optimize Assets/Models/Prop.zmodel Assets/Models/PropOpt.glb --opts '{"max_tris":5000,"max_texture_size":1024}' --json
```

## Художественное моделирование

В [рецепте фотоаппарата](modeling/camera.json) корпус, оптика и кнопка построены по поперечным сечениям, а лицевая панель и линза расписаны по поверхности. В [рецепте тритона](modeling/newt.json) тело, лапы, хвост и жабры образуют одну сетку. Гребень и глаза имеют собственные материалы. Рельеф спины выполнен симметричным мазком, узор кожи нанесён после развёртки.

Для воспроизведения запустите команды из корня репозитория. Укажите существующий проект через `-p`. Можно работать без окна редактора и GPU.

```powershell
zengine -p C:\Games\Demo model build docs/modeling/camera.json Assets/Camera.zmodel --check --export-glb Assets/Camera.glb --json
zengine -p C:\Games\Demo model build docs/modeling/newt.json Assets/Newt.zmodel --check --export-glb Assets/Newt.glb --json
zengine -p C:\Games\Demo model sheet Assets/Camera.zmodel camera.png --mode color --no-wireframe --tile-size 560 --pick 280,280 --json
zengine -p C:\Games\Demo model sheet Assets/Newt.zmodel newt.png --mode color --no-wireframe --tile-size 560 --pick 280,280 --json
```

### Как править модель по изображению

1. Получите лист в режиме `color` с цветами материалов и встроенными картами альбедо. Для проверки базовой сетки до модификаторов используйте `--raw`. Здесь применяется упрощённый студийный свет. Для проверки окончательного PBR-материала используйте `pbr-sheet` в редакторе.
2. Передайте одну или несколько пар `--pick X,Y` с теми же параметрами листа. Начало координат в верхнем левом углу всего PNG. В JSON-параметрах `SheetOpts` эквивалентом будет `"picks":[[280,280],[291,287]]`. Отчёт `data.report.hits` содержит ответы в том же порядке. Для фона, плиток с референсами и точек за пределами изображения возвращается `null`.
3. Возьмите `part`, `local` и `local_normal` из ближайшего по глубине попадания. Используйте `local` как точку пути кисти, а `local_normal` как направление `facing`. Также доступны мировая точка `world`, нормаль `normal`, `face`, `material` и `uv`. Идентификатор грани относится к показанной сетке. При демонстрации позы, морфа или вырожденном масштабе локальные данные будут `null`. При изменении кадрирования точки нужно снять заново.
4. Примените операцию через `model op Assets/Newt.zmodel "@edit.json"`, повторите `model sheet` и `model check`. Для воспроизводимой правки сохраните изменения и в исходном рецепте.

### Построение формы

Задавайте `sweep` или `volume` в поле `primitive` шага `new_part`. Их также принимают `model new --primitive` и `ModelSession.AddPart`. Ось Y направлена вверх, вид спереди смотрит от отрицательных Z. Размеры задаются в локальных единицах детали, затем к ней применяются масштаб, поворот и положение.

**Сечения `sweep`.** Каждое сечение содержит `center:[x,y,z]`, два положительных полуразмера `radii:[rx,ry]`, необязательные угол скручивания `twist_deg` и показатель суперэллипса `exponent` от 1 до 32. При 1 получается ромб, при 2 эллипс, при 5–8 скруглённый прямоугольник. Параметр `width_axis` задаёт начальное направление ширины, по умолчанию вдоль X или Y. Дальше система переносит ориентацию по кривой.

- Число вершин кольца `segments` от 3 до 512. Для четырёхугольных торцов выбирайте чётное число. При `steps:1` сечения соединяются напрямую, при 2–64 линия центров интерполируется по Катмуллу — Рому. Избегайте разворота на 180° и радиусов шире изгиба.
- Метка `tag` выделяет вершины кольца и полосу граней до следующего сечения. Торцы имеют метки `cap_start` и `cap_end`. Для них доступны режимы `strip`, `ngon`, `fan` и `open`. Боковая полоса и торцы получают раздельные UV сразу.

**Объём `volume`.** Формы из `shapes` обрабатываются по порядку. Сначала добавьте основной объём, затем применяйте `mode` со значениями `union`, `subtract` или `intersect`. Параметр `blend` задаёт ширину плавного перехода в локальных единицах. Для парных элементов используйте `symmetry:"x"`, `"y"` или `"z"`. Грани получают индекс `material` и метку `tag` определяющей формы, вершины тоже получают метки.

| Форма | Параметры |
|---|---|
| `ellipsoid` | `center`, три полуоси `radii`, углы `rotation_deg` |
| `box` | `center`, полные размеры `size`, радиус `rounding`, углы `rotation_deg` |
| `limb` | `points` из двух и более точек `[x,y,z,радиус]`. Радиус меняется вдоль оси отростка |

Параметр `resolution` задаёт разрешение сетки по длинной стороне от 16 до 256, по умолчанию 80. Для тонких деталей нужно несколько ячеек поперёк. Слишком узкие зазоры могут закрыться. После извлечения поверхности выполняется `smooth_iterations` проходов сглаживания от 0 до 32. Перед покраской добавьте `uv_unwrap`, например с `method:"box"`. Четырёхугольная сетка объёма служит основой для скульптинга. Для мимики и сложных сгибов проверяйте направление петель и деформации отдельно.

### Деформация по опорным точкам

Кисть `warp` одновременно смещает несколько ориентиров и плавно распределяет движение по поверхности. Её удобно применять для изменения силуэта и мимики. Измерьте локальные координаты через `--pick`. В каждой паре `from` задаёт исходную точку, `to` задаёт целевую. Пропустите `to`, чтобы закрепить ориентир. Указывайте от 1 до 128 разных точек и положительный радиус влияния. При симметрии указывайте только одну сторону. Точки в плоскости симметрии должны оставаться в ней.

```json
{"op":"sculpt","part":"Newt","brush":"warp","morph":"Grin","radius":0.255,"symmetry":"x",
 "controls":[{"from":[0.18,0.32,-1.202],"to":[0.21,0.392,-1.190]},
             {"from":[0,0.275,-1.208]},{"from":[0.335,0.40,-1.17]}]}
```

С полем `morph` операция записывает отдельную форму с заданным именем, сохраняя исходные позиции. Повторное использование имени обновляет форму. Без этого поля меняется базовая сетка. Топология, UV и веса сохраняются. Поле `mask_tag` ограничивает набор вершин. Для просмотра формы из примера передайте в `model sheet` параметр `--opts '{"morph_weights":{"Grin":1}}'`. Для привязки новых ориентиров снимайте базовую сетку без морфов.

### Рельеф и покраска

В шаге `sculpt` кисть `relief` смещает вершины по нормали на `height`. Отрицательное значение создаёт бороздку. Каждый мазок воздействует на вершину один раз, включая область перекрытия зеркальных копий. Для ограничения используйте `mask_tag` вершин или граней.

```json
{"op":"sculpt","part":"Newt","brush":"relief","points":[[0.22,0.47,-0.13],[0.21,0.48,0.11],[0.16,0.45,0.42]],
 "radius":0.14,"radii":[0.09,0.14,0.08],"pressure":[0.15,1,0.1],"height":0.047,"symmetry":"x","facing":[0,1,0]}
```

Кисть рельефа и мазки `paint` используют одни параметры. Одна точка `points` даёт отпечаток, несколько задают линию. Обязателен положительный `radius`. Для переменного радиуса и нажима укажите по одному значению на точку в массивах `radii` и `pressure`. Радиусы должны быть положительными, нажим и твёрдость `hardness` задаются от 0 до 1. Доступны `falloff` со значениями `smooth`, `sharp`, `sphere`, `linear` и зеркальная `symmetry`. Вектор `facing` отсекает противоположные нормали. Он не проверяет заслонение соседней поверхностью с такой же нормалью.

```json
{"op":"paint","part":"Newt","size":1024,"material":0,"padding":2,
 "layers":[{"name":"Cheeks","opacity":0.8,"mask_tag":"head","strokes":[
   {"points":[[0.52,0.322,-1.062]],"radius":0.06,"symmetry":"x","facing":[0,0,-1],"color":[255,145,108]}
 ]}]}
```

Слои наносятся по порядку. Можно задавать `opacity` для слоя и для отдельного мазка, `mask_tag` граней для слоя и режимы смешивания `normal`, `multiply`, `screen`, `overlay`. Цвета задаются тройками sRGB от 0 до 255. Карта умножается на `base_color` материала. Для точного задания цветов краской используйте белый материал.

Покраска требует UV без перекрытий в диапазоне 0–1. Координаты мазка вычисляются в 3D с обеих сторон UV-шва. Карта квадратная, `size` от 16 до 4096, `padding` от 0 до 32 пикселей. Без `base` сохраняется имеющаяся встроенная RGB-карта того же размера, новая начинается с белого. Явный `base:[r,g,b]` создаёт фон заново. Для общего материала создаётся копия. В следующем шаге укажите индекс из `details.material`. Слои редактируются в рецепте с пересборкой. В материал и GLB попадает итоговая PNG.

### Расстояние вдоль поверхности

Для кисти `relief` и каждого мазка в `paint` есть параметр `distance`. По умолчанию `spatial` измеряет расстояние в пространстве детали. Это полезно, например, для сквозной окраски. Для губ, век, одежды и соседних складок выбирайте `surface`. Режим работает с любым каналом покраски и с рельефом на любом уровне детализации.

Движок проецирует отсчёты мазка на ближайшую поверхность в пределах радиуса и ищет кратчайшие пути по смежным граням. Для этого он использует вершины и дополнительные точки перехода на рёбрах. На соседней грани при покраске дополнительно рассчитывается путь через общее ребро. Разрывы UV этому не мешают. Расстояние приближённое, на редких сетках точность зависит от формы полигонов. Маски и фильтр `facing` по-прежнему ограничивают результат. Каждый отсчёт проецируется независимо. На крутом повороте снимайте достаточно точек через `--pick`, чтобы линия между ними не проходила через другую складку.

В [сравнении на лентах](modeling/folds.json) обе ленты окрашены одинаковым мазком сверху. При просмотре снизу красный след остаётся только на левой ленте с `spatial`. Проверка сборки отмечает две специально разнесённые детали предупреждениями `floating`.

### Скульптинг на нескольких уровнях

Операция `multires` добавляет в начало стека модификаторов уровни Catmull–Clark. Уровень 0 — исходная сетка. На последующих уровнях сохраняются смещения вершин относительно локальной касательной, второй касательной и нормали. При изменении крупной формы и повороте основы мелкие детали следуют за поверхностью. Для каждой детали можно создать от 1 до 6 уровней при лимите 2 млн итоговых граней. Изменять количество уровней можно в сторону увеличения.

```json
[
  {"op":"multires","levels":3},
  {"op":"multires","level":3,"sculpt":{"brush":"relief","distance":"surface","points":[[0,0,-0.5]],"height":0.012,"radius":0.06}},
  {"op":"multires","level":0,"sculpt":{"brush":"grab","center":[0,0,-0.5],"offset":[0,0.07,0],"radius":0.5}}
]
```

- В `multires.sculpt` без `level` редактируется самый детальный уровень. Отдельная операция `sculpt` редактирует основу. Создавайте морфы на уровне 0. Для удаления смещений только с уровня 2 выполните `{"op":"multires","level":2,"clear_level":true}`.
- Листы `model sheet --level N` показывают указанный уровень. `--raw` отключает сразу все модификаторы. В `model describe` поле `detailVertices` содержит число вершин с сохранёнными смещениями от уровня 1 до последнего.
- Перед операциями, меняющими топологию основы, сохраните копию исходника и примените `apply_modifiers`. Это объединит уровни в одну сетку. При экспорте GLB движок вычисляет самый детальный уровень и оставляет исходный `.zmodel` редактируемым.

### Карты материала и перенос высоты в геометрию

Поле `channel` операции `paint` определяет, куда записывать результат. У каждого канала независимые слои в рецепте. По умолчанию используется самый детальный уровень скульптуры до остальных модификаторов. Если точки взяты с основы, укажите `level:0`. Для продолжения покраски сохраняйте тот же размер карты.

| Канал | Значение мазка | Хранение |
|---|---|---|
| `albedo` | `color:[r,g,b]` в sRGB, 0–255 | Базовый цвет |
| `normal` | `normal:[x,y,z]` в касательном пространстве, z ≥ 0, либо RGB `color` | Нормализованный вектор в RGB, нейтральный фон [128,128,255] |
| `roughness` | `value` от 0 до 1, от гладкой до матовой поверхности | Канал G в metallic-roughness. R и B сохраняются, прежний множитель шероховатости учитывается в G |
| `metallic` | `value` от 0 до 1 | Канал B в metallic-roughness. R и G сохраняются |
| `occlusion` | `value` от 0 до 1 | Канал R карты окклюзии |
| `emissive` | `color:[r,g,b]` в sRGB, 0–255 | Карта свечения с отдельным множителем материала |
| `height` | `value` от 0 до 1, нейтральное значение 0.5 | Одноканальные данные в серой RGB-карте. При экспорте GLB индекс текстуры записан в `material.extras.zengineHeightTexture.index` |

Укажите `base_value` для нового фона скалярной карты. Без него операция продолжит текущую карту. Команда `{"op":"displace","material":0,"level":3,"strength":0.04,"midlevel":0.5}` сдвигает вершины вдоль нормалей на разность между высотой и нейтральным уровнем, умноженную на `strength`. Отсчёты на UV-швах усредняются. Высота и нейтральный уровень квантованы до 8 бит. Смещение применяется один раз за операцию, повторные операции суммируются. Для воспроизведения рельефа в сторонних программах используйте `displace` до экспорта GLB. Само поле `extras` не включает смещение в других рендерах.

В [примере медальона](modeling/medallion.json) растительный орнамент нанесён на четыре карты. После переноса высоты на уровень 4 изменены общая выпуклость на уровне 1 и силуэт на уровне 0. Уровни можно сравнить в режиме `clay` без влияния текстур. Запустите команды из корня репозитория в PowerShell, указав путь к своему проекту.

```powershell
zengine -p C:\Games\Demo model build docs/modeling/medallion.json Assets/Medallion.zmodel --check --json
zengine -p C:\Games\Demo model sheet Assets/Medallion.zmodel base.png --level 0 --mode clay --no-wireframe
zengine -p C:\Games\Demo model sheet Assets/Medallion.zmodel detail.png --level 4 --mode clay --no-wireframe
zengine -p C:\Games\Demo model sheet Assets/Medallion.zmodel result.png --mode color --no-wireframe
zengine -p C:\Games\Demo model sheet Assets/Medallion.zmodel normals.png --mode normal_map --no-wireframe
zengine -p C:\Games\Demo model export Assets/Medallion.zmodel roughness.png --map roughness --material 0
zengine -p C:\Games\Demo model export Assets/Medallion.zmodel height.png --map height
zengine -p C:\Games\Demo model export Assets/Medallion.zmodel normal.png --map normal
zengine -p C:\Games\Demo model export Assets/Medallion.zmodel Medallion.glb
```

Для просмотра на поверхности используйте `--mode normal_map`, `--mode roughness` и `--mode height`. Режим `normals` остаётся диагностикой геометрии. Экспорт через `--map` даёт саму текстуру PNG без освещения и интерфейса. Шероховатость экспортируется в оттенках серого.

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

Для покраски используйте `ModelSession.Paint`. В `RenderSheet` можно передать те же точки, что и в CLI.

```csharp
using var newt = ModelSession.Open("Assets/Newt.zmodel");
newt.Paint([new { name = "Cheeks", strokes = new[] {
    new { points = new[] { new[] { 0.52f, 0.322f, -1.062f } }, radius = 0.06f,
          symmetry = "x", color = new[] { 255, 145, 108 } }
} }], size: 1024, part: "Newt");
using var preview = newt.RenderSheet("Temp/cheeks.png",
    new { mode = "color", wireframe = false, picks = new[] { new[] { 256, 256 } } });
newt.Save("Assets/NewtPainted.zmodel");
```

В этом примере карта высоты поднимает рельеф на втором уровне, а кисть `grab` меняет основу.

```csharp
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
