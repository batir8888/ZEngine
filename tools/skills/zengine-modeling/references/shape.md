# Форма, полигональные операции и UV в `zmodel`

## Примитивы (`new_part`)

Все примитивы строятся с чистой топологией, валидными UV и наружным обходом граней по часовой стрелке в левосторонней системе Y-up:

| `primitive.kind` | Основные параметры |
|---|---|
| `cube` | `size: [x, y, z]`, `center: [x, y, z]`, `subdivisions: 1` |
| `quadsphere` | `radius: 0.5`, `subdivisions: 2` (100% квады, без треугольных полюсов), `center` |
| `uv_sphere` | `radius: 0.5`, `segments: 16`, `rings: 12`, `center` |
| `cylinder` | `radius: 0.5`, `height: 1.0`, `segments: 16`, `height_segments: 1`, `cap: "strip"\|"ngon"\|"fan"\|"open"`, `center` |
| `cone` | `radius: 0.5`, `height: 1.0`, `segments: 16`, `cap`, `center` |
| `torus` | `major_radius: 0.5`, `minor_radius: 0.15`, `major_segments: 24`, `minor_segments: 12`, `center` |
| `plane` | `width: 1.0`, `depth: 1.0`, `segments_x: 1`, `segments_z: 1`, `center` |

## Селекторы граней (`faces` / `query`)

- `"all"` или `{"all": true}` — все грани части.
- `{"tag": "top"}` (или просто `"top"`) — грани с указанным тегом.
- `{"facing": "+Y", "max_deg": 45}` — грани, нормаль которых отклоняется от направления не более чем на `max_deg`. Поддерживаются `"+X"`, `"-X"`, `"+Y"`, `"-Y"`, `"+Z"`, `"-Z"`, `"front"` (`+Z`), `"back"` (`-Z`), `"top"`, `"bottom"`, `"left"`, `"right"`.
- `{"material": 0}` — грани заданного слота материала.
- `{"box_min": [-0.5, 0.0, -0.5], "box_max": [0.5, 1.0, 0.5]}` — грани, центр которых попадает в AABB.
- `{"indices": [0, 1]}` — выбор по явным индексам граней.

## Основные полигональные операции

- **`transform`**: `translate`, `rotate_deg` (Эйлер YXZ), `scale`, `pivot` (по умолчанию центр AABB). Отрицательный определитель `scale` автоматически инвертирует обход граней.
- **`tag_faces`**: сохраняет выбранные грани под именем `tag` для последующих шагов.
- **`inset`**: вставляет контур внутрь выбранных граней (`thickness` 0.001..0.95, `depth` вдоль нормали, `tag_inner`, `tag_rim`).
- **`extrude`**: выдавливает выбранные грани вдоль нормали на `distance` или на явный вектор `offset`, с масштабированием верха `scale` (`tag_top`, `tag_sides`).
- **`bevel`**: снимает фаску по рёбрам (`width`).
- **`subdivide`**: сглаживание Catmull-Clark (`levels` 1..5), даёт чистую квад-сетку с сохранением `crease`.
- **`mirror`**: отражает меш относительно оси (`axis`: `"x"`/`"y"`/`"z"`) и сваривает вершины на плоскости симметрии в пределах `merge_threshold`.
- **`solidify`**: придаёт толщину оболочке (`thickness`, `offset` в −1..1) со сшиванием граничного обода.
- **`smooth`**: лапласово сглаживание вершин (`iterations`, `factor`).
- **`merge_by_distance`**: сварка близких вершин (`threshold`) с удалением вырожденных граней.
- **`flip_normals`**: переворот обхода выбранных (или всех) граней.

## UV-развёртка

1. При необходимости отметь швы по двугранному углу: `{"op": "auto_seams", "part": "Body", "angle_deg": 60.0}`.
2. Разверни и упакуй острова в `[0, 1]^2`:

```json
{"op": "uv_unwrap", "part": "Body", "method": "lscm", "margin_px": 4, "atlas_size": 512}
```

Доступные методы `method`: `box` (автоматически режет швы между проекциями осей), `lscm` (конформная развёртка по островам с гармонической релаксацией), `planar_x`, `planar_y`, `planar_z`, `cylindrical_y`, `spherical`. Все методы упаковывают острова с пиксельным отступом `margin_px`.
