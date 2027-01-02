# Текстурирование, материалы, запекание и покраска в `zmodel`

Все текстуры внутри `.zmodel` хранятся как встроенные PNG (RGBA8), при экспорте в `.glb` упаковываются в BIN-чанк. Цветовые карты (`albedo`, `emissive`) обрабатываются с конверсией sRGB ↔ linear через пакет `color`, а скалярные карты и карты нормалей — в линейном пространстве.

## 1. Процедурные бесшовные текстуры (`proc_tex`)

Генерируются с физическим масштабом `meters_per_tile` на базе периодического шума пакета `noise` и при `generate_normal: true` дополнительно строят карту нормалей:

| `pattern.kind` | Параметры |
|---|---|
| `gradient` | `angle_deg`, `color_a`, `color_b` |
| `cellular` | `cells`, `jitter`, `edge_distance` (`F2 - F1`), `seed`, `color_a`, `color_b` |
| `fbm_noise` | `frequency`, `octaves`, `seed`, `color_a`, `color_b` |
| `wood` | `rings`, `grain_freq`, `seed`, `color_a`, `color_b` |
| `fabric` | `warp_threads`, `weft_threads`, `color_a`, `color_b` |
| `brick` | `rows`, `cols`, `mortar_width`, `color_brick`, `color_mortar`, `variation`, `seed` |
| `stone` | `cells`, `mortar_width`, `seed`, `color_a`, `color_b`, `color_mortar` |

```json
{
  "op": "proc_tex",
  "name": "bricks",
  "width": 256,
  "height": 256,
  "meters_per_tile": 1.0,
  "material": 0,
  "generate_normal": true,
  "normal_strength": 2.0,
  "pattern": { "kind": "brick", "rows": 8, "cols": 4, "mortar_width": 0.06 }
}
```

## 2. Нормали 1:1 по изображению (`photo_normal`)

Восстанавливает касательную карту нормалей по встроенной текстуре (`source_texture`) с опциональной эквализацией направленного освещения, сглаживанием шума, усилением деталей и оператором Шарра 3×3:

```json
{
  "op": "photo_normal",
  "source_texture": 0,
  "output_name": "surface_normal",
  "material": 0,
  "strength": 2.5,
  "detail": 0.5,
  "blur_radius": 1,
  "equalize_lighting": true,
  "invert_y": false,
  "tileable": true
}
```

## 3. Проекция текстур в UV (`project_tex`)

Переносит 2D-текстуру (`source_texture`) в UV-пространство модели через `triplanar`, `box`, `planar_x`, `planar_y`, `planar_z` или `cylindrical_y` с дилатацией швов `padding`:

```json
{
  "op": "project_tex",
  "part": "Body",
  "source_texture": 0,
  "mode": "triplanar",
  "scale": 1.0,
  "sharpness": 4.0,
  "size": 256,
  "padding": 4,
  "material": 0
}
```

## 4. Стек слоёв материалов (`material_stack`)

Комбинирует слои (`fill`, `procedural`, `paint`, `filter`) с прозрачностью `opacity`, режимами смешивания (`normal`, `multiply`, `screen`, `overlay`, `add`, `subtract`, `darken`, `lighten`, `soft_light`) и масками (`uniform`, `noise`, `height_range`, `slope`) и запекает результат в встроенные карты `albedo`, `normal`, `metallic_roughness` (ORM: R=AO, G=Roughness, B=Metallic) и `height`:

```json
{
  "op": "material_stack",
  "part": "Body",
  "material": 0,
  "size": 256,
  "padding": 4,
  "layers": [
    {
      "name": "WoodBase",
      "kind": "procedural",
      "pattern": { "kind": "wood", "rings": 8.0 },
      "roughness": 0.65,
      "metallic": 0.0
    },
    {
      "name": "Dirt",
      "kind": "fill",
      "albedo": [0.18, 0.14, 0.10],
      "roughness": 0.9,
      "opacity": 0.6,
      "blend": "multiply",
      "mask": { "kind": "noise", "frequency": 6, "octaves": 3, "seed": 7, "threshold": 0.5, "contrast": 2.0 }
    },
    {
      "name": "Grade",
      "kind": "filter",
      "hue_deg": 0.0,
      "saturation": 1.1,
      "lightness": 0.0,
      "input_black": 0.02,
      "input_white": 0.98,
      "gamma": 1.0
    }
  ]
}
```

## 5. Запекание карт (`bake`)

Запекает карты с `high_part` на UV-развёртку `low_part` (или на саму себя) через `TriBvh` с клеткой (`cage_offset`), фолбэком по ближайшей поверхности и многопроходной дилатацией (`padding_px`):

- Доступные карты `maps`: `normal`, `object_normal`, `ambient_occlusion` (`ao`), `curvature`, `height`, `thickness`, `material_id`.
- Карты `normal`, `ambient_occlusion` и `height` автоматически привязываются к соответствующим слотам указанного материала.

```json
{
  "op": "bake",
  "low_part": "Low",
  "high_part": "High",
  "maps": ["normal", "ao", "curvature"],
  "size": 256,
  "cage_offset": 0.05,
  "max_ray_dist": 0.25,
  "ao_samples": 16,
  "ao_radius": 0.5,
  "padding_px": 6,
  "material": 0
}
```

## 6. Покраска кистью (`paint`)

Поддерживает как 2D-штрихи по UV (`uv_points: [[u, v], ...]`), так и бесшовные 3D-штрихи по поверхности (`points: [[x, y, z], ...]`) с настройками `radius`, `hardness`, `opacity`, `spacing`, `blend`, `color` (RGBA 0..1) и `erase`:

```json
{
  "op": "paint",
  "part": "Body",
  "material": 0,
  "size": 256,
  "points": [[-0.4, 0.2, 0.5], [0.4, 0.2, 0.5]],
  "radius": 0.12,
  "hardness": 0.6,
  "opacity": 0.9,
  "blend": "normal",
  "color": [0.85, 0.2, 0.15, 1.0]
}
```
