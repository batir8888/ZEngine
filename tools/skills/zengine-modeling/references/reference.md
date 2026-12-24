# Подгонка по референсам и экранная правка

`model calibrate` восстанавливает камеру по известным точкам, `model fit` подгоняет исходную сетку по силуэтам и ориентирам, `screen_edit` и `fit_landmarks` редактируют модель по координатам плитки, а `symmetrize` достраивает невидимую сторону. Для интерактивного перетаскивания контуров мышью есть утилита `tools/modeling/contours.py` (Python 3 + Tk).

## 1. Подготовка и выбор ракурса

Открой исходные изображения в полном разрешении. Определи фас, профиль, три четверти и перспективное сокращение. Возьми одну известную меру для масштаба и выпиши ширины, высоты и места смены кривизны в долях высоты. Для лица дополнительно сравни линию глаз, ширину челюсти, выступ носа и положение уха. По одному фасу глубина не определена — проверь допущение в профиль.

Рендери до и после с одинаковыми `views`, `tile_size` и мировым `focus:[min,max]`. Без `focus` после изменения габаритов камера может перекадрировать объект.

| Ввод | Система координат |
|---|---|
| `--pick X,Y` | Абсолютный пиксель целого CPU-листа от левого верхнего угла. Используй исходный PNG без масштабирования. В JSON `SheetOpts` эквивалент — `"picks":[[X,Y],…]` |
| `screen_edit`, `project_paint`, `fit_landmarks` | Пиксель одной плитки без служебной строки, Y вниз. Проще снять один вид `--raw`. Воспроизведи тот же `frame` и `focus` |
| `sculpt`, `paint` | Локальные точки поверхности детали из `hits[].local`. `local_normal` годится для `facing` |
| `--focus` | Мировые координаты. Попадание даёт `world` и `normal`. В CLI: `--focus=-1,0,-1,1,2,1` |

```powershell
& $z -p $project model sheet $model "$out/front.png" --raw --view front --tile-size 512 --mode color --no-wireframe --pick 256,256 --json
```

В `data.report.hits` порядок совпадает с `--pick`; для фона, плиток референсов и точек вне изображения возвращается `null`. Проверь `part`, `local`, `local_normal`, `world`, `normal`, `face`, `material`, `uv`. При показе позы, морфа или вырожденном масштабе локальные поля пусты. После смены топологии, уровня, камеры или формы снимай точки заново.

## 2. Сопоставление силуэтов (`M-2`)

```powershell
& $z -p $project model sheet $model "$out/compare.png" --mode color --no-wireframe --view front --view side --ref "$project/front.png" --ref "$project/side.png" --opts '{"compare":{"tolerance":16,"overlay":0.45}}' --json
```

- Для отдельных файлов передай по одному `--ref` на вид в том же порядке. Если обе проекции на одном листе, повтори один путь и задай `compare.crops:[[x,y,w,h],…]` в пикселях исходника.
- Для прозрачного фона используй `compare.alpha:true`; иначе цвет фона берётся от левого верхнего угла области или из `background:[r,g,b]` с допуском `tolerance` на канал. Исключи подписи, рамки, шкалы и тени.
- Масштаб равномерен по высоте, центры совмещены по горизонтали. Серый — совпадение, красный — лишнее, голубой — недостающее.
- В `data.report.comparisons` смотри `refs_loaded`, `reference_bounds` (правый нижний угол исключён), `iou`, `extra`, `missing` (в пикселях плитки) и `width_errors_px` (средняя разность ширины по десяти полосам сверху вниз). Реальные размеры проверяй отдельно.

Для отдельных областей и отслеживаемых ориентиров задай `compare.regions` (`target` в пикселях исходного фрагмента референса; отслеживается вершина `part`/`vertex` или `world:[x,y,z]`):

```json
{"views":["front","side"],"tile_size":512,"refs":["front.png","side.png"],
 "compare":{"overlay":0.42,"tolerance":16,"regions":[
  {"name":"Лицо","view":0,"rect":[160,40,192,168],"landmarks":[{"name":"Нос","world":[0,1.58,-0.13],"target":[255,132]}]},
  {"name":"Кисть","view":0,"rect":[32,160,94,105]},
  {"name":"Подол","view":1,"rect":[92,256,328,160]}]}}
```

В `report.comparisons[].regions` выводятся IoU, лишняя и недостающая площадь, `contour_mean_px`, `contour_max_px` (расстояния между границами в обе стороны) и ошибки ориентиров. Высокое совпадение контура не оценивает внутренние черты, материал и глубину.

## 3. Экранная правка (`M-1`), `warp`, `contours.py` и `fit_landmarks` (`M-29`, `M-30`)

Сначала сними `model sheet --raw --view front --tile-size 512`. Одинаковые `view`, `tile_size` (128–2048) и необязательный `focus` фиксируют одну камеру по исходной сетке (без модификаторов, поз и морфов):

```json
{"op":"screen_edit","part":"Face",
 "frame":{"view":"front","tile_size":512,"lasso":[[145,225],[234,222],[223,306],[164,292]]},
 "stroke":{"points":[[180,251,0],[192,283,0]],"radius":38,"pressure":[0.9,0.5]},
 "drag":[-6,3],"depth":0.001,"tag":"cheek","morph":"CheekTest"}
```

Лассо, траектория и трафарет пересекаются (достаточно одного). `drag` в пикселях (Y вниз), `depth` в метрах вдоль взгляда. Проверяется луч с учётом всех видимых частей; `through:true` внутри `frame` отключает отсечение закрытых поверхностей. `mask` ограничивает тегом вершин, `tag` помечает результат для `sheet --highlight`. С полем `morph` база не меняется (просмотр через `{"morph_weights":{"CheekTest":1}}`).

Для плавной правки силуэта на основе без смены топологии примени `warp` (1–128 разных точек; пропусти `to`, чтобы закрепить ориентир; при симметрии указывай одну сторону, точки на плоскости должны оставаться в ней):

```json
{"op":"sculpt","part":"Vessel","brush":"warp","morph":"Tilt","radius":0.064,
 "controls":[{"from":[0.037,0.226,0],"to":[0.037,0.241,0]},{"from":[0.029,0.184,0]}]}
```

На складках и губах выбирай `distance:"surface"` в каждом мазке `paint` или кисти `relief`. `facing` отсекает только противоположные нормали, но не закрытую соседнюю поверхность с тем же направлением.

### Интерактивные контуры (`tools/modeling/contours.py`)

```powershell
python tools/modeling/contours.py $model --view front --view side --ref front.png --ref side.png
```

Окно (Python 3 + Tk) запускает долгоживущий Rust-процесс через Cargo. `--options` принимает JSON `SheetOpts`.
1. Выбери деталь и радиус (по умолчанию захватываются граничные и силуэтные рёбра; «Захватывать все рёбра» разрешает внутренние).
2. Задай защищённые теги вершин; «Защитить совпадения» фиксирует вершины у уже совмещённых границ в пределах 1,5 px.
3. Потяни ребро (`Esc` — отмена, `Ctrl+Z`/`Ctrl+Y` — последние 100 правок).
4. Для ориентиров: `Shift+ЛКМ` выбирает вершину, обычный клик ставит цель на одном или нескольких видах, `ПКМ` удаляет, `Enter` применяет одним действием.
5. `Ctrl+S` сохраняет копию; в рецепт пишутся `contour_drag` и `fit_landmarks` (повторная сборка обходится без PNG).

`fit_landmarks` вручную (одинаковый индекс вершины в нескольких камерах с заметным углом между лучами):

```json
{"op":"fit_landmarks","part":"Panel","radius":0.5,"tolerance_px":0.4,"lock_radius":0.12,
 "views":[
   {"frame":{"view":"front","tile_size":256},"landmarks":[{"vertex":60,"target":[139,135]},{"vertex":61,"target":[149.7,128]}]},
   {"frame":{"view":"side","tile_size":256},"landmarks":[{"vertex":60,"target":[145,135],"weight":0.8}]}
 ]}
```

`strength` ослабляет правку, `protect` перечисляет неприкосновенные теги. При почти параллельных лучах ошибка в пикселях сильно влияет на глубину.

## 4. Калибровка камеры (`M-37`)

Укажите размер квадратного кадра и пары `point`/`pixel` (X вправо, Y вниз; прямоугольное фото предварительно кадрируй в квадрат). `point` — мировые метры или ссылка на деталь, вершину, грань либо `mount` из [сборки](assemblies.md).

```powershell
$calibration = @'
{
  "tile_size": 256, "projection": "auto",
  "landmarks": [
    {"point": [-1,-1,-1], "pixel": [64,192]},
    {"point": [ 1,-1,-1], "pixel": [192,192]},
    {"point": [-1, 1,-1], "pixel": [64,64]},
    {"point": [-1,-1, 1], "pixel": [64,192]},
    {"point": {"part":"Body"}, "pixel": [75.52,128], "weight": 2}
  ]
}
'@
$camera = (& $z -p $project model calibrate $model --opts $calibration --json | ConvertFrom-Json).data
$sheet = @{ views = @($camera.view); tile_size = $camera.tile_size } | ConvertTo-Json -Depth 12 -Compress
& $z -p $project model sheet $model "$project/camera.png" --opts $sheet
```

- `orthographic` требует ≥ 4 точки, `perspective` — ≥ 6 (разнесённых по глубине и кадру; компланарные дают ошибку). `auto` при близких ошибках предпочитает ортографию. `huber_px` (по умолчанию 2 px) снижает вес выбросов.
- В ответе: `rms_px` (включая выбросы), `inliers`, `max_px`, `observations[].error_px`, `depth_observable`, `meters_per_pixel_at_target` и готовый объект `view` (`eye`, `target`, `up` + `fov_y_deg` или `ortho_height_m`). Передавай `view` в `views` листа, `frame.view` экранной правки или `targets[].views[].view` подгонки.

## 5. Автоподгонка по маскам и ориентирам (`M-40`, `M-41`, `M-43`)

Пример с двумя ракурсами в `docs/modeling/`: маски `references/front.png`, `side.png`, `occluded.png`, рецепт `reference-target.json`, настройки `reference-fit.json`.

```powershell
$model = 'Assets/Subject.zmodel'
$opts = '@docs/modeling/reference-fit.json'
& $z -p $project model build docs/modeling/reference-target.json $model --history
& $z -p $project model fit $model --opts $opts --out "$project/comparison.png"
& $z -p $project model fit $model --opts $opts --apply
& $z -p $project model sheet $model "$project/result.png" --view front --view side --view persp --mode color
```

| Поле | Назначение |
|---|---|
| `mask`, `ignore` | Путь к PNG (от корня проекта или абсолютный) либо объект с `source`. Белое — область действия; при наличии прозрачности по умолчанию берётся альфа |
| `color`, `tolerance` | RGB 0–255 и допуск на канал (несколько деталей из одного файла) |
| `alpha`, `threshold`, `invert` | Явный выбор альфы/яркости, порог 0–255 (по умолчанию 128), инверсия |
| `crop` | `[x,y,width,height]` в пикселях исходника (приводится к квадрату `tile_size`) |
| `landmarks` | `{"vertex":0,"target":[104,152],"weight":1}` (индексы исходной сетки) |
| `protect`, `locked` | Теги вершин и индексы неподвижных вершин |
| `weight` | Положительный вес вида или ориентира |

- Вначале выполняется глобальное выравнивание масштаба и положения (`aligned_steps`; отключается фиксированными вершинами, ориентирами или `align:false`).
- Силуэт сравнивается в обе стороны; согласованная по одному виду вершина двигается вдоль луча, по двум — фиксируется. По умолчанию: `tile_size=256`, `iterations=12`, `strength=0.8`, `max_step_px=8`, `smooth_steps=4`, `tolerance_px=0.6` (`iterations=0` — диагностика без правки). Лимиты: до 16 видов, 128–1024 px на сторону, до 8 388 608 px суммарно, до 64 итераций, до 500 000 вершин детали.
- На PNG: левый/средний столбцы — до/после (коралловый — лишнее, бирюзовый — недостающее, жёлтые стрелки — к контуру, белые крестики — ориентиры, штриховка — `ignore`); правый — опора первой поправки (серый — не наблюдаемо, голубой — 1 вид, зелёный — несколько, охристый — закреплено).
- В JSON: `targets[].before`, `after`, `loss_px`, `accepted`, `iou`, `support`, `remaining` (`world_delta_m`, `not_visible`, `unobserved`).
- Без `--apply` модель не меняется; `--dry-run` приоритетнее `--apply` и отключает PNG; `--include-step` добавляет шаг `apply_fit` в JSON. При `--apply` шаг пишется в рецепт (при включённой истории доступна отмена). Исходные PNG для повтора не нужны.

## 6. Плоскость симметрии (`M-42`)

```powershell
& $z -p $project model inspect $model --part Body --opts '{"symmetry":{},"limit":1}' --json
$step = '{"op":"symmetrize","part":"Body","mode":"complete","plane":{"normal":"+X","offset_m":0},"keep_positive":true}'
& $z -p $project model preview $model $step "$project/mirror.png"
```

Плоскость задаётся в локальных координатах уравнением `dot(normal,p) = offset_m`. `reflected_rms_m` показывает среднеквадратичное расстояние отражённых точек до поверхности.
- `mode:"complete"` — сохраняет выбранную половину, отражает и соединяет по сечению; `plane.protect` исключает целые связные компоненты с отмеченными вершинами (при `multires` уровни предварительно примени).
- `mode:"balance"` — сближает стороны без смены связности с силой `strength` (0–1); `plane.protect` сохраняет отмеченные вершины.

В C#: `ModelTools.Calibrate(modelPath, opts)`, `ModelTools.Fit(modelPath, opts, apply: false, outPng: path, includeStep: true)` и `ModelSession.Step` / `ModelTools.Call("model.op", ...)` для `symmetrize`.
