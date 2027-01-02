# Справочник операций рецепта `zmodel` (Фазы 1–3)

Актуальный список всех поддерживаемых операций всегда можно получить командой `zmodel schema`.

## Геометрия, топология и модификаторы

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
  {"op": "boolean", "part": "Body", "target_part": "Cutter", "mode": "difference"},
  {"op": "add_modifier", "part": "Body", "kind": "subdivision", "levels": 1},
  {"op": "apply_modifiers", "part": "Body"},
  {"op": "array", "part": "Body", "count": 3, "offset": [1.2, 0.0, 0.0]},
  {"op": "weighted_normals", "part": "Body", "auto_smooth_deg": 60.0},
  {"op": "displace", "part": "Body", "strength": 0.04, "frequency": 4.0, "seed": 7},
  {"op": "shrinkwrap", "part": "Body", "target_part": "Target", "offset": 0.0, "blend": 1.0},
  {"op": "slice", "part": "Body", "point": [0.0, 0.0, 0.0], "normal": [0.0, 1.0, 0.0], "cap": true},
  {"op": "halve", "part": "Body", "axis": "x", "keep_positive": true, "cap": false},
  {"op": "symmetrize", "part": "Body", "axis": "x", "positive_to_negative": true},
  {"op": "bridge_faces", "part": "Body", "f0": 0, "f1": 1},
  {"op": "cap_hole", "part": "Body"},
  {"op": "grid_fill", "part": "Body", "rings": 2},
  {"op": "triangulate", "part": "Body"},
  {"op": "quadrangulate", "part": "Body", "max_angle_deg": 15.0},
  {"op": "spin", "part": "Body", "faces": {"facing": "+X"}, "axis": "y", "center": [0.0, 0.0, 0.0], "angle_deg": 90.0, "steps": 6},
  {"op": "repair", "part": "Body", "mode": "all"}
]
```

## Скульптинг, ремеш, LOD и риггинг

```json
[
  {"op": "sculpt", "part": "Body", "brush": "inflate", "points": [[0.3, 0.4, 0.0]], "radius": 0.35, "strength": 0.08, "symmetry_x": true},
  {"op": "volume", "name": "Blob", "voxel_size": 0.1, "smooth_k": 0.08, "primitives": [{"kind": "ellipsoid", "center": [0.0, 0.0, 0.0], "radii": [0.4, 0.5, 0.4]}]},
  {"op": "voxel_remesh", "part": "Body", "voxel_size": 0.08, "smooth_iterations": 2, "project_to_source": true},
  {"op": "quad_remesh", "part": "Body", "target_faces": 256, "smooth_iters": 2},
  {"op": "decimate", "part": "Body", "ratio": 0.5},
  {"op": "generate_lods", "part": "Body", "ratios": [0.5, 0.25], "prefix": "Body_LOD"},
  {"op": "transfer", "part": "Low", "source_part": "High", "uv": true, "weights": true, "max_dist": 0.5},
  {"op": "rig_from_template", "template": "humanoid", "height": 1.75},
  {"op": "bone_chain", "prefix": "cape", "parent": "Chest", "start": [0.0, 1.3, -0.15], "end": [0.0, 0.5, -0.25], "count": 3},
  {"op": "auto_skin", "part": "Body", "falloff_power": 2.0, "smooth_iterations": 2, "max_influences": 4},
  {"op": "smooth_weights", "part": "Body", "iterations": 2, "factor": 0.5},
  {"op": "motion_clip", "name": "Idle", "keys": [{"time": 0.0, "rotations_deg": {"Spine": [0.0, 0.0, 0.0]}}, {"time": 1.0, "rotations_deg": {"Spine": [0.0, 15.0, 0.0]}}]},
  {"op": "pose", "part": "Body", "clip": "Idle", "time": 0.5},
  {"op": "two_bone_ik", "name": "arm_ik", "root": [0.0, 0.0, 0.0], "mid": [0.0, 0.5, 0.0], "end": [0.0, 1.0, 0.0], "target": [0.4, 0.7, 0.0], "pole": [0.0, 0.5, 1.0]}
]
```

## Процедурные генераторы, персонажи, сборки и референсы

```json
[
  {"op": "curve", "name": "Pipe", "points": [[0.0, 0.0, 0.0], [0.0, 0.6, 0.0], [0.6, 0.8, 0.0]], "closed": false},
  {"op": "curve_to_mesh", "curve": "Pipe", "name": "PipeMesh", "radius": 0.05, "profile_segments": 10, "substeps": 4},
  {"op": "lathe", "name": "Vase", "profile": [[0.2, 0.0], [0.35, 0.4], [0.18, 0.8]], "segments": 20, "caps": true},
  {"op": "loft", "name": "Hull", "sections": [[[-0.3, 0.0, -0.3], [0.3, 0.0, -0.3], [0.3, 0.0, 0.3], [-0.3, 0.0, 0.3]], [[-0.2, 0.8, -0.2], [0.2, 0.8, -0.2], [0.2, 0.8, 0.2], [-0.2, 0.8, 0.2]]]},
  {"op": "sweep", "name": "Rail", "path": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.5, 0.5, 0.0]], "profile": [[-0.05, -0.05], [0.05, -0.05], [0.05, 0.05], [-0.05, 0.05]]},
  {"op": "patch", "name": "Panel", "c00": [-0.5, 0.0, -0.5], "c10": [0.5, 0.0, -0.5], "c11": [0.5, 0.0, 0.5], "c01": [-0.5, 0.0, 0.5], "bulge": 0.2, "nu": 4, "nv": 4},
  {"op": "warp", "part": "Body", "kind": "twist", "axis": "y", "amount": 45.0, "frequency": 1.0},
  {"op": "lattice", "part": "Body", "corner_offsets": [[0.1, 0.0, 0.0]], "strength": 1.0},
  {"op": "sketch", "name": "Bracket", "points": [[0.0, 0.0], [1.0, 0.0], [0.5, 0.8]], "depth": 0.2},
  {"op": "hardware", "name": "Bolt", "kind": "bolt", "radius": 0.05, "length": 0.2},
  {"op": "architecture", "name": "House", "width": 6.0, "depth": 4.0, "floors": 2, "roof_style": "gable", "add_stairs": true},
  {"op": "trim_strip", "name": "Cornice", "path": [[0.0, 3.0, 0.0], [6.0, 3.0, 0.0]], "width": 0.25, "v_min": 0.0, "v_max": 0.25},
  {"op": "foliage", "name": "Tree", "preset": "deciduous", "trunk_height": 2.5, "branch_levels": 2, "seed": 42},
  {"op": "scatter", "name": "Rocks", "target_part": "Ground", "source_part": "Rock", "count": 12, "seed": 1, "min_spacing": 0.2},
  {"op": "panelize", "part": "Body", "faces": {"facing": "+Y"}, "gap": 0.05, "groove_depth": 0.02, "frame_depth": 0.02},
  {"op": "route_cable", "name": "Wire", "waypoints": [[0.0, 1.0, 0.0], [2.0, 1.0, 0.0]], "radius": 0.03, "sag": 0.15, "brackets": true},
  {"op": "damage", "part": "Body", "strength": 0.04, "frequency": 4.0, "seed": 7},
  {"op": "field", "part": "Body", "field_kind": "height", "action_kind": "displace", "amount": 0.05, "min_val": 0.0, "max_val": 1.0},
  {"op": "geo_graph", "name": "Procedural", "output_node": "out", "nodes": [{"id": "out", "op": "cube", "size": [1.0, 1.0, 1.0]}]},
  {"op": "anatomy", "name": "Character", "kind": "body", "height": 1.75, "voxel_size": 0.08},
  {"op": "garment", "name": "Tunic", "width": 0.8, "height": 0.9, "segs_x": 8, "segs_y": 8, "center": [0.0, 1.0, 0.0], "wrap_radius": 0.25},
  {"op": "drape", "part": "Tunic", "body_part": "Character", "iterations": 12, "gravity": 0.02, "clearance": 0.02},
  {"op": "groom", "name": "Hair", "guides": [[[0.0, 1.6, 0.0], [0.05, 1.4, -0.1], [0.08, 1.1, -0.15]]], "ribbon_width": 0.04, "clumps_per_guide": 2},
  {"op": "path_array", "name": "Posts", "source_part": "Post", "path": [[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]], "count": 5, "align": true},
  {"op": "parameters", "key": "height", "value": 1.75},
  {"op": "socket", "name": "hand_grip", "kind": "attach", "parent_part": "Body", "position": [0.0, 1.0, 0.0]},
  {"op": "mate", "child_part": "Cap", "mode": "coaxial", "parent_pos": [0.0, 1.0, 0.0], "parent_axis": [0.0, 1.0, 0.0]},
  {"op": "set_pivot", "part": "Body", "mode": "base_center", "keep_world_pos": false},
  {"op": "collider", "source_part": "Body", "kind": "convex_hull"},
  {"op": "impostor", "source_part": "Tree", "resolution": 128, "planes": 2},
  {"op": "optimize", "part": "Body", "max_tris": 2000, "uv_margin": 4, "uv_size": 512},
  {"op": "fit_reference", "part": "Body", "anchors": [[0.0, 0.5, 0.0]], "targets": [[0.0, 0.6, 0.0]], "radius": 0.5, "strength": 1.0},
  {"op": "contour_drag", "part": "Body", "anchor": [0.5, 0.0, 0.0], "delta": [0.1, 0.0, 0.0], "radius": 0.4},
  {"op": "checkpoint", "label": "v1"}
]
```

## UV, материалы, текстуры, запекание и покраска

```json
[
  {"op": "set_material", "material": 0, "name": "Metal", "base_color": [0.75, 0.78, 0.82, 1.0], "metallic": 0.8, "roughness": 0.3},
  {"op": "assign_material", "part": "Body", "faces": {"tag": "cap"}, "material": 0},
  {"op": "auto_seams", "part": "Body", "angle_deg": 60.0},
  {"op": "uv_unwrap", "part": "Body", "method": "lscm", "margin_px": 4, "atlas_size": 512},
  {"op": "uv_op", "part": "Body", "mode": "relax", "margin_px": 4, "atlas_size": 512},
  {"op": "proc_tex", "name": "stone", "width": 256, "height": 256, "meters_per_tile": 1.0, "material": 0, "generate_normal": true, "pattern": {"kind": "stone", "cells": 6}},
  {"op": "photo_normal", "source_texture": 0, "output_name": "stone_nrm", "material": 0, "strength": 2.5},
  {"op": "project_tex", "part": "Body", "source_texture": 0, "mode": "triplanar", "scale": 1.0, "sharpness": 4.0, "size": 256, "padding": 4, "material": 0},
  {"op": "material_stack", "part": "Body", "material": 0, "size": 256, "padding": 4, "layers": [{"name": "Base", "kind": "fill", "albedo": [0.5, 0.5, 0.5], "roughness": 0.5}]},
  {"op": "smart_material", "part": "Body", "kind": "edge_wear", "width": 256, "height": 256, "strength": 1.0, "material": 0},
  {"op": "bake", "low_part": "Body", "high_part": "Body", "maps": ["normal", "ao", "curvature"], "size": 256, "ao_samples": 16, "material": 0},
  {"op": "paint", "part": "Body", "material": 0, "size": 256, "uv_points": [[0.2, 0.2], [0.8, 0.8]], "radius": 0.1, "color": [0.9, 0.2, 0.1, 1.0]},
  {"op": "project_paint", "part": "Body", "view_dir": [0.0, 0.0, 1.0], "color": [0.9, 0.2, 0.2, 1.0], "opacity": 0.85, "material": 0, "size": 256}
]
```
