# Персонажи, костюмы, волосы и деформации

Полный конвейер для персонажей, одежды, волос, рига, анимации, контактов, стилизованных материалов и LOD. Готовые эталонные рецепты в `docs/modeling/`: `portrait.json`, `atelier.json`, `dynamics.json`, `pennant.json`.

## 1. Пропорции и анатомические заготовки (`M-4`, `M-7`)

Сначала сопоставь [ориентиры по ракурсам](reference.md). Оцени массу головы без причёски, посадку шеи и плеч, профиль лба/носа/губ/подбородка, долю головы к росту, уровень таза/локтей/коленей, силуэт кистей и опору стоп. До покраски убедись, что ключевые формы читаются в `clay`.

```json
[
  {"op":"anatomy","name":"Face","template":"head","resolution":72,"controls":{"eyes":1.12,"jaw":0.94}},
  {"op":"adjust_anatomy","part":"Face","controls":{"spacing":1.03,"chin":0.86}},
  {"op":"curvature_mask","part":"Face","tag":"ridge","range":[0.035,1]},
  {"op":"sculpt","part":"Face","brush":"detail","points":[[-0.03,0.02,-0.09],[0.03,0.02,-0.09]],
   "radius":0.009,"max_edge":0.0025,"height":0.0007,"alpha":"pores","spacing":0.2,"stabilize":0.5}
]
```

`controls` задаются относительно 1 в диапазоне `0.3–1.8`, `resolution` — `24–192`. `adjust_anatomy` регенерирует основу — меняй пропорции **до** ручных правок и скиннинга. После выбора разрешения зафиксируй его, иначе изменятся индексы ориентиров.

| `template` | `controls` | Особенности |
|---|---|---|
| `head` | `width, depth, jaw, eyes, spacing, nose, mouth, ears, chin` | Отдельные группы век, губ и бровей. Стабильные индексы для `Blink`, `Smile`, `JawOpen` при фиксированном разрешении |
| `body` | `shoulders, hips, waist, arms, legs, build, head` | Нейтральная стойка, парные зоны с суффиксами `.L` и `.R` |
| `hand` | `palm, thumb, index, middle, ring, little, spread, thickness` | Отдельные пальцы и ладонь |
| `creature` | `trunk, snout, tail, horns, legs, ears, build` | Добавочные объёмы и вычитания в `shapes`. `custom:true` начинает с пустого поля |

`detail.max_edge` дробит длинные рёбра в области мазка. `alpha` принимает `solid`, `ring`, `scales`, `pores`, `weave`, `star`, `flutes` или матрицу яркости 0–255; `angle_deg`, `spacing`, `stabilize` (0–1), `curvature:[min,max]` и `planes` управляют отпечатком. Независимые слои на уровне `multires`:

```json
[
  {"op":"multires","part":"Face","levels":2,"level":1,"layer":"Pores",
   "sculpt":{"brush":"detail","points":[[0,0,-0.1]],"radius":0.018,"height":0.0004,"alpha":"pores"}},
  {"op":"multires","part":"Face","level":1,"layer":"Crease",
   "sculpt":{"brush":"detail","points":[[0,-0.06,-0.09]],"radius":0.012,"height":-0.001,"alpha":[[0,0,0],[0,255,0],[0,0,0]]}},
  {"op":"multires","part":"Face","level":1,"layer":"Crease","weight":0.6}
]
```

## 2. Выкройки, швы, отделка и ткань (`M-3`, `M-6`, `M-19`, `M-23–M-26`)

Интерактивный редактор выкроек (Python 3 + Tk): `python tools/modeling/patterns.py docs/modeling/atelier.json --part Skirt`. В JSON индексы краёв с нуля и длины в метрах; в окне `patterns.py` края с единицы и длины в мм (`Shift` — привязка 5 мм, `ПКМ` — вставка точки, `Delete` — удаление).

- `pattern.panels[].outline` — простой многоугольник (3–512 точек) в XY без повторения первой точки. `allowance` добавляет припуск. `pleats` задаёт `pitch`, `amplitude`, `angle_deg` и профиль `wave`/`knife`/`box`. Первый край шва `a` ведёт длину `b`. `gather` (1–10) задаёт сборку, `tension` (0–1) действует при драпировке, `reverse` меняет порядок пар.
- `alter_pattern` перестраивает выкройку и зависимую отделку (принимает `lengths`, `points`, `pleats`, `seams`, `allowance`). Редактируй конструкцию до ручного скиннинга.

```json
{"op":"alter_pattern","part":"Skirt","panel":"Front","lengths":[[0,1.48]],"allowance":0.009}
```

Операция `trim` принимает `path` в модельном пространстве или `edge:["Skirt","Front.0"]` (`closed:true` без повтора первой точки, `surface`, `gap`, `transfer:true`):

| `kind` | Параметры и контроль |
|---|---|
| `embroidery` | `radius`, `pitch`, `motif` (пары «доля шага, поперечный сдвиг»). Постоянный шаг по длине дуги, остаток у концов |
| `ruffle` | `width`, `amplitude`, `pitch`, `gather`, `profile`, `density`. Первая строка остаётся на линии крепления |
| `lace` | Ряды `pattern` из `#` и `.` (точка удаляет ячейку, первый ряд сплошной), `scallop`. На замкнутом крае — целое число раппортов. При упрощении закрепляй `eyelets` и `lock_boundary` |
| `cord` | `radius`, `flatness`, профиль `section`, `turns`. На замкнутом пути число оборотов целое. `over:["Under"]` приподнимает шнур над ранее построенным |
| `braid` | Три нити: `width` и `order` (номера верхней нити на пересечениях, например `[0,2,1,0,2,1]`) |

### Разделение пересечений и драпировка

```json
[
  {"op":"separate","part":"Cape","colliders":["Torso"],"gap":0.003,"iterations":8},
  {"op":"drape","part":"Cape","colliders":["Torso"],"pins":["start"],"fabric":"silk",
   "frames":45,"dt":0.016,"iterations":8,"gravity":[0,-9.81,0],"damping":0.06,"friction":0.3,
   "gap":0.003,"self_gap":0.0015,"floor":0}
]
```

- `separate` исправляет вершины относительно неподвижных коллайдеров в мировых координатах (для открытых листов `open:true` вытесняет по лицевой нормали). Сложные костюмы считай от внутренних деталей к внешним.
- `drape` запекает результат в сетку (Верле; `self_gap` включает самоколлизию; `allow` исключает пары тегов; `preserve` фиксирует силуэт; `tension` меняет длину связей вдоль мазка; `seams:[[a,b],…]` или `sew:[["left","right"]]` удерживают шов без сварки). Ткани: `silk`, `cotton`, `leather`, `velvet`, `lace`, `satin`, `rubber`, `corset`; `constraints:[stretch,shear,bend]` переопределяет жёсткости (0–1). Лимиты: `dt` 0.00001–0.1 с, 1–600 кадров, 1–64 итерации, до 100 млн вершинных итераций.
- Для открытого полотна с известными краями проверяй деталь через `model check $model --part Skirt` с `{"expected_holes":2}`. В смешанной сборке допустимо `{"closed":false,"check_contacts":true}` (замкнутые детали проверяй отдельно).
- `remaining_collider_vertices: 0` не гарантирует отсутствие пересечений рёбер/граней — всегда запускай `model check` и осматривай несколько видов. Для игры настраивай компоненты `Cloth` операцией `dynamics`.

## 3. Волосы, карточки и шерсть (`M-5`, `M-28`)

```json
[
  {"op":"groom","name":"Curls","guides":[[[0,1.7,0],[0.12,1.55,0],[0.09,1.35,0.07]]],
   "radius":0.012,"flatness":0.38,"count":5,"spread":0.025,"clump":0.6,
   "turns":1.25,"curl":0.018,"steps":12,"twist_deg":40,"tip":0.04,"comb":[0,-0.01,0.03]},
  {"op":"groom","name":"Fuzz","scalp":"Ear","cards":true,"radius":0.0007,"steps":3,
   "fur":{"roots":600,"length":0.013,"variation":0.3,"seed":24,"mask":"outside"}}
]
```

- `guides` — мировые координаты; `cards:true` строит ленты (для двусторонности включи `double_sided` у материала). Теги `roots` и `lock_0`, `lock_1`, … выделяют корни и грани прядей.
- `scalp` привязывает корни к ближайшей поверхности (проверяй нормали); `fur` распределяет 1–50 000 корней по площади (`variation` 0–0.95, `density_map` и `length_map` — матрицы 0–255 по UV скальпа). Каждая прядь получает свой прямоугольник в UV-атласе.
- `drawings` позволяет рисовать направляющие прямо на видимой поверхности `scalp`, `profile` задаёт опорные сечения по возрастанию `at` (0–1), `edit_groom` — расчёсывать, делить (`split`) и запекать симуляцию прядей (`simulation`):

```json
[
  {"op":"groom","name":"Fringe","scalp":"Face","radius":0.008,
   "drawings":[{"frame":{"view":"front","tile_size":256},"points":[[105,56],[122,75],[157,88]],"lift":0.012}],
   "profile":[{"at":0,"width":0.7,"flatness":0.35},{"at":0.48,"width":1.2,"flatness":0.43,"exponent":4,"twist_deg":60},
              {"at":1,"width":0.03,"twist_deg":118}],"tolerance":0.0004},
  {"op":"edit_groom","part":"Fringe","segments":8,"steps":2,
   "edits":[{"locks":[0],"split":true,"comb":[0.024,0,0.008]},{"locks":[1],"start":0.48,"comb":[0.009,-0.01,0]}],
   "simulation":{"frames":12,"iterations":8,"gravity":[0,-1.2,0],"wind":[0.3,0,0],"thickness":0.8}}
]
```

При `transfer:true` веса и морфы переносятся с `scalp`. Для движения в игре привяжи группу `roots` к слою `dynamics`.

## 4. Ретопология по направляющим (`M-10`, `M-13`, `M-14`)

```json
[
  {"op":"patch","name":"Low","resolution":[16,20],"project":"Sculpt","max_distance":0.06,
   "offset":0.001,"transfer":true,"hide_source":true,
   "controls":[[[-0.1,1.2,0],[0.1,1.2,0]],[[-0.08,0.9,0],[0.08,0.9,0]]]},
  {"op":"feature_loops","name":"Lids","source":"Face","feature":"eyelid","center":[0.036,-0.006,-0.095],
   "radii":[0.017,0.008],"width":0.004,"guides":{"mirror":"x","copy_uv":true,"density":[[1,2,2,1],[1,3,3,1]]}},
  {"op":"stitch","name":"Joined","a":["PanelA","right"],"b":["PanelB","left"],
   "max_distance":0.002,"closed":false,"hide_sources":true}
]
```

- `patch`: `periodic:true` строит замкнутую петлю (≥ 4 точки на строку без повтора первой, UV разрезается); граничные теги — `start`, `end`, `left`, `right`. `transfer:true` барицентрически переносит веса и морфы; `hide_source` скрывает исходник.
- `feature_loops`: `feature` — `eyelid`, `lips`, `web`, `joint`, `hem`, `cord`. Центр — `center`, ориентир или `bone`. `guides` поддерживает `density`, `pins`, `lock_boundary`, `mirror`, `copy_uv`.
- `stitch`: сваривает границы двух участков с одинаковым числом вершин, сохраняя раздельные углы UV, теги, веса и дельты.

## 5. Риг, веса, мимика и клипы (`M-11`, `M-16`)

Цепочка костей, сглаживание и перенос скиннинга:

```json
[
  {"op":"bone_chain","names":["Upper","Lower"],"points":[[0,1,0],[0.3,1,0],[0.6,1,0]],"bind":"Sleeve"},
  {"op":"smooth_weights","part":"Sleeve","iterations":3,"factor":0.35,"pins":["start"]},
  {"op":"transfer_skin","source":"Sleeve","part":"Lining","max_distance":0.03,"morphs":true}
]
```

Риг по ориентирам, кости скручивания, контролы (лимиты, позы, выражения, виземы, IK/FK) и корректирующие формы:

```json
[
  {"op":"landmark_rig","landmarks":{"a":[0,1.4,0],"b":[0.3,1.4,0],"c":[0.55,1.4,0]},
   "bones":[{"name":"Upper","from":"a","to":"b"},{"name":"Lower","from":"b","to":"c"}],"bind":["Arm"]},
  {"op":"twist_weights","bone":"Lower","parts":["Arm"],"segments":5},
  {"op":"rig_controls","limits":[{"bone":"Lower","min":[-80,-50,-115],"max":[80,50,115]}],
   "poses":{"Curl":{"pose":{"Lower":[0,0,70]}}},"expressions":{"Happy":{"Smile":0.8}},"visemes":{"AH":{"JawOpen":0.54}},
   "ik":[{"upper":"Upper","lower":"Lower","control":"Reach","target":[0.43,1.22,0],"pole":[0,1,1]}]},
  {"op":"pose_corrective","part":"Arm","morph":"ElbowVolume","volume":"Lower",
   "drivers":[{"bone":"Upper","axis":2,"range":[0,30,60]},{"bone":"Lower","axis":2,"range":[0,65,125]}]}
]
```

- Для предпросмотра весов: `--mode weights` с `--opts '{"weight_bone":"Lower"}'`.
- Для проверки IK в `model sheet --opts`: `{"ik":[{"upper":"Upper","lower":"Lower","target":[0.43,0.89,0],"pole":[0,1,1]}]}` (углы вернутся в `report.solved_pose`).
- В `model sheet --opts` можно задать `{"controls":{"Reach":0.65,"Happy":1,"AH":0.25}}` (в игре — `Animator.SetFloat`).
- `corrective` связывает готовый морф с углами суставов (`axis`: 0/1/2, `range:[начало,пик,конец]`). `pose_corrective` создаёт сам морф (`volume`, `target` или `clearance`).
- `motion_clip` задаёт возрастающие `keys` с `time` от нуля, `pose`, `translations` и `morph_weights`. Для просмотра кадра на `portrait.json`:

```json
{"views":["front","persp"],"clip":"Smile","time":0.25}
```

## 6. Аудит контактов в движении и динамика `Cloth` (`M-3`, `M-15`, `M-20`)

Проверка для `dynamics.json` (`model check --opts`): `HighStep` специально провоцирует пересечение бедра и юбки (`ok:true`, `data.passed:false`):

```json
{"closed":false,"expected_islands":null,"check_contacts":false,
 "motion":{"clip":"Walk","fps":30,"limit":32,
  "layers":[{"part":"Form","faces":"thigh","layer":2,"mask":4},{"part":"Skirt","layer":4,"mask":2}],
  "poses":{"HighStep":{"pose":{"Left":[32,0,0]}}}}}
```

Для просмотра позы отдельно передай в `--sheet-opts`: `{"pose":{"Left":[32,0,0]},"focus":[[-0.37,0.52,-0.36],[0.37,1.18,0.36]]}`. В `data.contacts` смотри `samples`, `total_events` и `events` (время, пара деталей, грани, теги, глубина, точка и границы). Устранение пересечения корректирующей формой с зазором по граням:

```json
{"op":"pose_corrective","part":"Skirt","morph":"HighStep",
 "drivers":[{"bone":"Left","axis":0,"range":[15,32,55]}],
 "clearance":{"collider":"Form","faces":"thigh","gap":0.012,"surface_gap":0.012,"pins":["belt"]}}
```

Операция `dynamics` создаёт штатные компоненты `Cloth`: у каждого слоя `part` укажи способ крепления (`pins`, `points`, `fixed_bones` или `pin_height`). Коллайдер ссылается на кость/узел (`parent`, сфера при нулевой высоте или капсула с `axis`, `radius`, `end_radius`). Доступны `stiffness`, `bend`, `thickness`, `friction`, `gravity`, `inertia`, `damping`, `restoration`, `restoration_tip`, `max_distance`, `wind`, `reduction`, `self_collision`.

## 7. Перенос слоёв, атлас и стили материалов (`M-9`, `M-17`, `M-18`, `M-27`)

### `bake_material` (перенос карт между слоями)

```json
{"op":"bake_material","part":"Low","material":0,
 "options":{"width":1024,"height":1024,"padding_px":8},
 "cages":[{"source":"Inner","target_faces":"inside","shell":"Shell","distance":0.035},
          {"source":"Outer","target_faces":"outside","source_faces":"lace","offset":0.008,"distance":0.02}]}
```

Каждый целевой треугольник относится ровно к одной группе; проверяй `ray_hits`, `fallback_hits`, `missed` (`allow_misses:true` разрешает пропуски). По умолчанию переносятся `albedo`, `normal`, `roughness`, `metallic`, `emissive` с корректной линеаризацией и пересчётом касательных базисов.

### `character_atlas`

```json
{"op":"character_atlas","name":"Character","parts":["Face","Body","Suit"],
 "keep":[0],"size":2048,"mip_levels":4,"texels_per_meter":640}
```

Объединяет совместимые части одного скелета до создания LOD (сохраняя UV-разрезы, веса, морфы). `keep` оставляет выбранные слоты самостоятельными. Для 4 mip-уровней требуется padding ≥ 8 px. Следи за `subpixel_charts`, `primitives_before`/`after`, `vertices_before`/`after`. Исходные части остаются скрытыми.

Пример для `portrait.json` (перед `pose_lods`, в нём заменить `"part":"Face"` на `"part":"Packed"`):

```json
{"op":"character_atlas","name":"Packed","parts":["Face","Crown","DropR","DropL","Locks","Bangs","Threads","Fringe"],
 "keep":[0],"size":1024,"mip_levels":3}
```

### Стили материалов и волокна

```json
{"op":"style","material":0,"style":{"kind":"skin","bands":4,"contour":1.5}}
```

| `kind` | Реакция |
|---|---|
| `toon` | Ступени рассеянного света (по умолчанию 3) и резкий блик |
| `skin` | Мягкий переход в тень, тёплая полутень и просвечивание (`wrap`) |
| `eye` | Узкий блик поверх мягкого отражения |
| `hair` | Два направленных блика вдоль V (`shift`) |
| `fabric` | Эллиптический блик по основе и утку и скользящее отражение |

`bands` (2–32 или 0 для непрерывного света), `softness`, `contour` (ширина линии в пикселях), `ink`, `sheen` (линейные RGB), `highlight`, `anisotropy`. Значение `null` возвращает стандартный PBR. Для ткани укажи `fiber_deg` в `pattern.panels` и `"style":{"kind":"fabric","flow_uv1":true}` либо используй `fiber`:

```json
{"op":"fiber","part":"Skirt","panels":[
 {"faces":{"tag":"Front"},"axis":[0,1,0]},
 {"faces":{"tag":"Band"},"angle_deg":90}],
 "style":{"kind":"fabric","anisotropy":0.88,"highlight":0.42,"sheen":[0.7,0.86,1]}}
```

`fiber` пишет направление в UV1. Для замены уже занятого канала укажи `replace:true`. На статической геометрии встроенный материал читает UV1 независимо от координат атласа освещения.

### Проверка в живом редакторе (`--mode pbr`)

```powershell
& $z -p $project editor start --headless --wait --json
& $z -p $project model sheet $model "$project/Blink.png" --mode pbr --view front --view persp --opts '{"clip":"Smile","time":0.25}' --json
& $z -p $project model sheet $model "$project/Happy.png" --mode pbr --view front --opts '{"controls":{"Happy":1}}' --json
```

Поддерживаются 1–8 видов, плитки 128–1024, `focus`, `pose`, `morph_weights`, `clip`, `time`, `controls`, `shadows:true`. Для `dynamics.json` задай `{"clip":"Walk","time":0.5,"simulate":true}` (до 30 с с шагом ≤ 1/60 с). Изолированная сцена не трогает открытую сцену пользователя.

## 8. Семейство LOD и стоимость на GPU (`M-14`, `M-21`, `M-22`)

```json
{"op":"pose_lods","part":"Face","ratios":[0.66,0.4],"heights":[0.48,0.16,0],
 "density":{"eyelid":14,"lips":12,"nose":4},
 "poses":{"Blink":{"morph_weights":{"Blink":1}},"Smile":{"controls":{"Happy":1}}},
 "samples":{"Smile":[0.25,0.5]},"max_error":0.004}
```

Сохраняет плотность вокруг век, рта и пальцев; при превышении `max_error` (в метрах) сохраняется прежнее семейство. В GLB нижние уровни пишутся отдельными узлами вне базовой сцены с `extras.ZENGINE_lodGroups`. Проверка отклонения и профилирование через `model check --opts`:

```json
{"closed":false,"expected_islands":null,"check_contacts":false,
 "deviation":{"source":"Face","target":"Face_LOD2","poses":{"Blink":{"morph_weights":{"Blink":1}},"Smile":{"controls":{"Happy":1}}},"max_error":0.004},
 "profile":{"samples":7,"shadow_views":1,"motion_vectors":true,"gpu":true}}
```

| Поле `data.profile.levels` | Смысл |
|---|---|
| `vertices`, `skinned_vertices`, `indices` | Потоки после разделения по нормалям, материалам и UV |
| `geometry_bytes`, `morph_bytes`, `texture_bytes`, `resident_bytes` | Оценка памяти буферов и mip RGBA8 до сжатия |
| `draws` | Верхняя оценка draw calls с `depth`, `shadow_views`, `motion_vectors` |
| `cpu_skin_ns` | Медиана времени CPU-скиннинга (без морфов), нс |
| `capture.passes`, `capture.pass_triangles`, `capture.batched_draw_calls`, `capture.median_pass_ms` | Фактические проходы и таймеры GPU (512×512, 0–4 каскада теней) |
| `capture.local_mb_before`, `capture.local_mb_after` | Локальная видеопамять процесса (если доступна в драйвере) |
| `duplicate_textures`, `capture.duplicate_uploads` | Дублирующиеся пиксели и повторные загрузки на GPU |
