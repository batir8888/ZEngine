# Справочник операций рецепта `zmodel` (Фаза 1)

Актуальный список поддерживаемых операций всегда можно получить командой `zmodel schema`.

## Геометрия и материалы

```json
[
  {"op": "new_part", "name": "Body", "primitive": {"kind": "cube", "size": [1.0, 1.0, 1.0], "subdivisions": 1}},
  {"op": "transform", "part": "Body", "translate": [0.0, 0.5, 0.0], "rotate_deg": [0.0, 15.0, 0.0], "scale": [1.0, 1.0, 1.0]},
  {"op": "tag_faces", "part": "Body", "tag": "top", "query": {"facing": "+Y", "max_deg": 30.0}},
  {"op": "inset", "part": "Body", "faces": {"tag": "top"}, "thickness": 0.2, "depth": 0.0, "tag_inner": "in", "tag_rim": "rim"},
  {"op": "extrude", "part": "Body", "faces": {"tag": "in"}, "distance": 0.25, "scale": 0.9, "tag_top": "cap", "tag_sides": "walls"},
  {"op": "bevel", "part": "Body", "width": 0.03},
  {"op": "subdivide", "part": "Body", "levels": 1},
  {"op": "mirror", "part": "Body", "axis": "x", "merge_threshold": 0.001},
  {"op": "solidify", "part": "Body", "thickness": 0.04, "offset": 0.0},
  {"op": "smooth", "part": "Body", "iterations": 2, "factor": 0.5},
  {"op": "merge_by_distance", "part": "Body", "threshold": 0.001},
  {"op": "flip_normals", "part": "Body", "faces": {"tag": "cap"}},
  {"op": "set_material", "material": 0, "name": "Metal", "base_color": [0.75, 0.78, 0.82, 1.0], "metallic": 0.8, "roughness": 0.3},
  {"op": "assign_material", "part": "Body", "faces": {"tag": "cap"}, "material": 0}
]
```

## UV, текстуры, запекание и покраска

```json
[
  {"op": "auto_seams", "part": "Body", "angle_deg": 60.0},
  {"op": "uv_unwrap", "part": "Body", "method": "lscm", "margin_px": 4, "atlas_size": 512},
  {"op": "proc_tex", "name": "stone", "width": 256, "height": 256, "meters_per_tile": 1.0, "material": 0, "generate_normal": true, "pattern": {"kind": "stone", "cells": 6}},
  {"op": "photo_normal", "source_texture": 0, "output_name": "stone_nrm", "material": 0, "strength": 2.5},
  {"op": "project_tex", "part": "Body", "source_texture": 0, "mode": "triplanar", "scale": 1.0, "sharpness": 4.0, "size": 256, "padding": 4, "material": 0},
  {"op": "material_stack", "part": "Body", "material": 0, "size": 256, "padding": 4, "layers": [{"name": "Base", "kind": "fill", "albedo": [0.5, 0.5, 0.5], "roughness": 0.5}]},
  {"op": "bake", "low_part": "Body", "high_part": "Body", "maps": ["normal", "ao", "curvature"], "size": 256, "ao_samples": 16, "material": 0},
  {"op": "paint", "part": "Body", "material": 0, "size": 256, "uv_points": [[0.2, 0.2], [0.8, 0.8]], "radius": 0.1, "color": [0.9, 0.2, 0.1, 1.0]}
]
```
