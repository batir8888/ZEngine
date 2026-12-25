# ZEngine projects with the `zengine` CLI

**Interact with ZEngine only through the `zengine` CLI and the engine's public C# API.** This applies to
inspecting and changing the project, controlling the editor and player, and running tests.
Do not automate the GUI, send RPC requests directly, call engine internals or access engine-managed data
(`.scene`, `.prefab`, `.zmodel`, `.meta`, project settings) directly.

You can edit game scripts and prepare inputs such as JSON recipes. For missing functionality, check
`zengine commands --json` and `zengine schema api --json`. If neither interface supports the operation,
report the limitation and continue with the supported work.

## Rules

- Always pass `--json` (or rely on it: without a terminal the output is JSON). stdout holds exactly one envelope
  `{ok, command, data, errors: [{code, message, file?, line?, col?}], warnings, durationMs}`; logs go to stderr.
- Branch on `errors[0].code` and the exit code, never on message text:
  0 ok · 1 INTERNAL / ALREADY_EXISTS / TOOL_MISSING / RUN_FAILED / CHECKS_FAILED / RESOLVE_FAILED / UNSAVED_CHANGES ·
  2 USAGE · 3 PROJECT_NOT_FOUND / PROJECT_INVALID · 4 PROJECT_LOCKED · 5 COMPILE_ERRORS · 6 TESTS_FAILED ·
  7 BUILD_FAILED · 8 UNREACHABLE / REMOTE_DISABLED (retry) · 9 TIMEOUT (retry) · 10 VALIDATION_FAILED · 11 NOT_FOUND.
- Read `warnings` too: they say when a change was made in the open editor and is not saved yet, when a value is out of
  the inspector range, when a batch editor did not save the scene.
- `zengine commands --json` lists every command, option and error; `zengine <command> --help` shows one.
- Every writing command takes `--dry-run`. Use `-p <project>` when the current folder is not inside the project.

## Look around

```sh
zengine project info --json              # name, scenes, build scenes, packages, editor open?
zengine scene list --json                # .scene files with GUIDs
zengine scene tree --json [--depth 2]    # objects: id, name, path, active, tag, components
zengine scene get "Player" --json        # one object with every component and property
zengine asset list --type prefab --json  # assets with path, GUID, type
zengine schema components --json         # component types; `schema component Light` for its properties
zengine schema script Enemy --json       # serialized fields of a C# script (what `component set` accepts)
zengine schema api --filter Rigidbody --json   # the C# API of the engine (types, members, signatures)
```

Addressing: objects by numeric `id` or hierarchy path (`Root/Child`, `Name#2` for the second of that name); assets by
`Assets/...` path or 32-hex GUID; components by type (`Light`, `Light#2`) or C# class name. Values are JSON (a bare
word is a string); in asset fields `Assets/...` becomes a GUID, in object fields `"@Root/Child"` becomes a reference.

## Change the project

```sh
zengine scene create Enemy --primitive capsule --pos 3,1,0 --component Rigidbody --json
zengine scene component set Enemy Rigidbody mass 2 --json
zengine scene component add Enemy EnemyAI --props '{"speed": 4, "target": "@Player"}' --json
zengine asset create material Assets/Materials/Enemy --props '{"color": [1, 0.2, 0.2]}' --json
zengine scene component set Enemy MeshRenderer material Assets/Materials/Enemy.mat --json
zengine prefab create Enemy Assets/Prefabs/Enemy.prefab --json
zengine scripts new EnemyAI --json        # a MonoBehaviour from the template (other templates: --template)
zengine scene validate --json             # broken references, ids, unknown types (exit 10)
zengine project validate --json           # .meta GUIDs, missing assets and objects (exit 10)
```

## The code loop

1. Edit `.cs` files under `Assets/`.
2. `zengine scripts compile --json` — exit 5 lists every error in `errors[]` with `file`, `line`, `col`
   (`--strict`: warnings fail too). Fix and repeat.
3. `zengine test run --json` (exit 6: `data.failures` has the message and stack); `zengine test list --json` shows
   each test's mode. Edit Mode tests are editor code (`zengine scripts new MyTests --template edit-mode-test` puts
   them in `Assets/Editor/Tests`); `test run` runs Edit Mode tests unless `--platform play|all`.
4. `zengine run --headless --frames 300 --screenshot shot.png --json` — runs the game without a window and sound;
   look at the PNG; `data.logErrors` holds errors from the game log.
5. `zengine build --json` (exit 7 on failure; `data` is the build report).

Run C# directly: `zengine scripts eval "Object.FindObjectsByType<Light>(FindObjectsSortMode.None).Length" --json`
(an expression, or statements ending in one; the project's types are available). Editor code can expose commands
for you: a static method with `[CliCommand("level.spawn", "...")]` runs with
`zengine cmd run level.spawn --arg count=3 --json`; `zengine cmd list --json` shows them with their arguments.

## A running editor

```sh
zengine editor start --headless --wait --json   # editor with its control server; returns when ready
zengine scene tree --live --json                 # its open scene, unsaved changes included
zengine scene component set Enemy Rigidbody mass 3 --json   # goes through the editor: one undo step
zengine editor undo --json
zengine editor screenshot shot.png --view game --json
zengine editor save --json
zengine editor stop --save --json
```

While an editor has the project open, writing commands go through it (its control server must be on: started with
`zengine editor start`, or Preferences > Allow local agents); otherwise they fail with PROJECT_LOCKED (exit 4).
`scripts compile/eval`, `cmd ...` and `schema script` run in that editor; without an editor the CLI starts a hidden
one for the call.

## The running game

```sh
zengine run --remote --headless --json    # the game with its control server; returns once it runs
zengine player status --json
zengine scene tree --game --json          # the scene the game plays (changes are not saved)
zengine scene component set Player Rigidbody mass 5 --game --json
zengine player input --key W --down true --json
zengine player input --mouse-delta-x 12 --mouse-delta-y -4 --json
zengine player step 10 --json
zengine player input --reset --json
zengine player screenshot frame.png --json
zengine player stop --json
```

Use `ZENGINE_SESSION=<name>` to run isolated parallel player instances (`Temp/ZEngineRemote.player.<name>.json`, `Logs/player.<name>.log`).

## Pointer and input checks

Play starts with a locked, hidden cursor by default, even when both keys are absent from the settings file.
Read `zengine project settings get defaultCursorLocked --json` and `zengine project settings get defaultCursorVisible --json`.
These defaults apply before Awake. For a mouse-driven menu set `Cursor.lockState = CursorLockMode.None;` and
`Cursor.visible = true;` on entry. Restore the gameplay mode on exit and gate camera and gameplay input while the menu is open.
For a game that always uses a free pointer, set both project defaults to false and true respectively.

Use `player input` to test the first menu, pause and resume. Headless clicks bypass OS pointer capture.
Report OS cursor behavior and browser pointer lock as unverified when they require a real user gesture.
Use client pixels from the top left for `player input --mouse-x ... --mouse-y ...`. C# `Input.mousePosition` starts at the bottom left.
While paused, `player step` uses the fixed timestep (default 0.02 s). Normal headless frames use 1/60 s.

## Baked lighting

`zengine lighting bake Assets/Scenes/Main.scene --samples 2048 --json` bakes the scene's ProbeVolumes and the
lightmaps of its Contribute GI objects on the GPU into `Main/LightingData.lighting` next to the
scene and points the scene at it, like Lighting > Generate Lighting. Close the editor first (the project is locked).

## 3D modeling (`zengine model`)

Build props, hard-surface assets, highpoly sculpts, game-ready lowpoly models and rigged characters natively as
`.zmodel` assets (imported directly by the engine and packed as `.glb` during builds).

Artist workflow:
1. Plan silhouettes, proportions in meters, symmetry (`halve` + `mirror`) and quad density before running commands.
2. Start from one clean base primitive (`quadsphere`, `cube`, `cylinder`, `profile` + `spin`) or run a parametric
   JSON recipe (`zengine model build recipe.json Assets/Models/Hero.zmodel --check --sheet hero_v1.png --json`).
3. Prefer connected single-mesh modeling (`extrude`, `extrude_along`, `inset`, `bevel`, `loop_cut`, `slice`,
   `bridge_faces`) with semantic selectors (`facing`, `outer: true` for cavities, coordinate ranges, `tag`, and
   `expect: N` so mis-selections fail loudly). Use `remesh` / `boolean` for organic sculpt bases and hard-surface
   blockouts.
4. Inspect every milestone visually with `zengine model sheet Assets/Models/Hero.zmodel sheet.png --ref ref.png --json`
   (modes: `clay`, `color`, `wireframe`, `normals`, `uv_checker`, `weights`, or `--mode pbr` in a live editor) and validate
   topology & spatial contacts (`self_intersect`, `zfight`, `floating`, holes, normals, triangle budget) via
   `zengine model check Assets/Models/Hero.zmodel --json`.
5. Game-ready finish: `model uv unwrap --method lscm`, `model bake --low Low --high High --map normal --map ambient_occlusion`,
   `model lod --ratio 0.5 --ratio 0.25`, `model rig template` + `auto_skin`, `model export Hero.zmodel Hero.glb`.
   To edit an existing `.glb`/`.fbx` without losing rig, weights, UVs or blend shapes, import it with
   `zengine model from-asset Assets/Models/Char.glb Assets/Models/Char.zmodel --json`.
6. From C# editor scripts or `zengine scripts eval`, use `ZEngine.Modeling.ModelSession` and `ModelTools`.

For art direction, keep a JSON recipe under version control. Rebuild it to retune layers or silhouettes.
Surface brushes use part-local metres. Screen brushes use tile pixels with the origin at the top left. Use the same camera and focus to pick and edit.

- Loft profiles with a `new_part` primitive like `{"kind":"sweep","segments":24,"steps":4,"sections":[{"center":[0,0,0],"radii":[0.2,0.1],"exponent":5,"tag":"grip"},{"center":[0,1,0],"radii":[0.08,0.08],"twist_deg":35}]}`.
  The section tag selects its ring and outgoing band. End faces are tagged `cap_start` and `cap_end`.
- Fuse organic volumes with `{"kind":"volume","resolution":80,"shapes":[{"shape":"ellipsoid","radii":[0.4,0.5,0.3]},{"shape":"limb","points":[[0.2,0.2,0,0.15],[0.65,0.35,0,0.07]],"blend":0.1,"symmetry":"x","tag":"ears"}]}`.
  Use `box` with `size` and `rounding` or `mode:"subtract"` to carve. Unwrap before texture paint.
- Use `model sheet Hero.zmodel preview.png --mode color --no-wireframe --raw --pick 256,210 --json`.
  Repeat `--pick` to trace a line on the PNG. Read `data.report.hits` in order. Skip nulls.
  Use `part`, `local` for the brush points and `local_normal` for `facing` to exclude opposite normals.
- Relief example: `{"op":"sculpt","brush":"relief","points":[[0,0,-0.3],[0.1,0.1,-0.3]],"radius":0.08,"pressure":[1,0.1],"height":0.02,"facing":[0,0,-1]}`.
  Use a negative height to incise. Use `radii` and `pressure` arrays of the same length as `points`.
- Fit landmarks with `{"op":"sculpt","brush":"warp","radius":0.25,"morph":"Smile","symmetry":"x","controls":[{"from":[0.18,0.32,-1.2],"to":[0.21,0.39,-1.19]},{"from":[0,0.27,-1.2]}]}`.
  Omit `to` to pin a point. Use `morph` to store a blend shape, omit it to edit the base mesh. Preview via sheet option `morph_weights`.
- Paint on unique UVs: `{"op":"paint","material":0,"size":512,"layers":[{"name":"Blush","opacity":0.6,"strokes":[{"color":[255,96,64],"points":[[0.15,0,-0.25]],"radius":0.12,"symmetry":"x"}]}]}`.
  Material colour multiplies the atlas. Shared materials are copied, so reuse the returned material index.
  Check `color` and `uv_checker` before exporting. Full recipes: `docs/modeling/camera.json` and `docs/modeling/newt.json`.
- Allocate a multires cage with `{"op":"multires","levels":3}`. Add detail with
  `{"op":"multires","level":3,"sculpt":{"brush":"relief","points":[[0,0,-0.5]],"radius":0.08,"height":0.02,"distance":"surface"}}`.
  Edit `level:0` or use ordinary sculpt for the coarse shape. Inspect with `model sheet ... --level 0` through the finest level.
  Detail is attached to subdivided surface frames. Apply modifiers before changing cage topology. `clear_level:true` clears one detail layer.
- For nearby folds use `"distance":"surface"` on relief brushes and individual paint strokes. Use points from the same
  displayed level on the intended surface. Paths follow face adjacency across UV seams. Use closely spaced points on sharp bends.
- Paint `channel:"normal"` with stroke `normal:[x,y,z]` in tangent space. Paint `"roughness"` or `"height"` with
  `value:0..1` and optional scalar background `base_value`. Use `model sheet --mode normal_map|roughness|height`,
  `model export Hero.zmodel map.png --map normal|roughness|metallic|height --material 0`, or
  `{"op":"displace","material":0,"strength":0.04,"level":3}` to convert a height map to actual relief.
  See `docs/modeling/medallion.json` and `docs/modeling/folds.json` for complete examples.

For the full modeling reference (characters, garments, texturing, assemblies, review, and procedural modeling), see `tools/skills/zengine-modeling/SKILL.md` and the recipes under `docs/modeling/`.

- `portrait.json` builds an editable head, strand guides, painted expression targets, materials, animation and a LOD family.
  For a blink, run `model sheet Hero.zmodel blink.png --view front --mode color --opts '{"clip":"Smile","time":0.25}'`.
  Use `--mode pbr` in a running editor. `fit_landmarks` and `contour_drag` work across views with protected regions.
- `atelier.json` joins pattern panels and adds trim. Use `alter_pattern` to rebuild dependent seams and trim after a resize.
  `dynamics.json` binds cloth and curls. Use `model check --opts` with `motion` for clip contacts and `simulate:true` in a PBR sheet to advance cloth.
- Use `feature_loops` and `stitch` for retopology, `landmark_rig` and `rig_controls` for joint and expression drivers,
  and `pose_corrective` for volume or clearance. Validate `pose_lods` with the `deviation` option of `model check`.
- Use `pbr_paint` for a multichannel stroke, `bake_material` with a separate cage for each layer, and `character_atlas`
  to merge compatible surfaces. Check draw calls, repeated texture uploads and skinning with
  `model check Hero.zmodel --opts '{"profile":{"gpu":true,"samples":7}}' --json`.
- `bracket.json` combines a constrained sketch, an editable boolean stack and generated hardware.
- Recipe validation, review & history: `model schema`, `model validate-recipe`, `model inspect`, `model measure`, `model diff`,
  `model preview`, `model explain`, `model repair`, `model history`, `model calibrate`, `model fit`, `model brush`.
- Procedural modeling, material stacks & game-asset finish (`tools/skills/zengine-modeling/references/shape.md` and `texturing.md`): `field`, `geo_graph`, `scatter`,
  `panelize`, `architecture`, `foliage`, `route_cable`, `damage`, `quad_remesh`, `curve`/`curve_edit`/`curve_to_mesh`,
  `material_layer`, `paint_path`, `proc_texture`, `smart_material`, `project_texture`, `trim_strip`, `uv_op`,
  `photo_to_normal`, `build_brush`, `colliders`, `add_socket`, `set_pivot`, `bake_impostor`, plus
  `model pack` (draw-call / atlas / LOD budget) and `model optimize` (poly / texture / error budget).
  Open editors auto-sync `.zmodel` scene instances when files change on disk or via `model.*` RPC.

## Multi-agent coordination

When several agents share one running editor, pass `--agent <id>` (or `ZENGINE_AGENT`) and optionally
`--if-match-rev <rev>` (or `ZENGINE_IF_MATCH_REV`) for optimistic concurrency, and `--session <name>`
(`ZENGINE_SESSION`) for isolated players:
- `zengine agent register --role level --note "building hub" --scope scene:Assets/Scenes/Main.scene --json`
- `zengine agent heartbeat`, `zengine agent list`, `zengine agent unregister`
- `zengine agent events --since 0 --exclude-self --json`
- `zengine lease acquire scene:Assets/Scenes/Main.scene#Props --ttl 120 --json`, `lease renew/release/list`
- `zengine scene batch @ops.json --label "Build Props" --json` (atomic batch, up to 256 ops)
- `zengine scene shard --json` / `zengine scene merge-shards --json`
- `zengine scripts compile --check-only --json` (isolated check in `Temp/ScriptCheck/<agent>`)
- `zengine editor undo --scene Assets/Scenes/Main.scene --json` (selective per-agent undo when commuting)

## Performance

`zengine bench run --scene Assets/Scenes/Main.scene --json` records frame times (avg, p95, p99, fps), load times,
memory and managed allocations; `zengine bench compare <base> <new> --fail-on-worse --json` compares two runs
(changes beyond 5 % are marked better or worse).

Live profiling (add `--game` to target a game started with `zengine run --remote`):
- `zengine profile capture [--frames N] [--out CSV]` — recent profiler samples as CSV.
- `zengine profile trace --out trace.json` — Chrome Trace / Perfetto JSON of CPU and GPU spans.
- `zengine profile recording --out run.zprof.json` — snapshot profiler history.
- `zengine profile compare base.zprof.json new.zprof.json` — offline regression diff (avg/p95/p99/GPU/tracks).
- `zengine profile memory` — live RAM, GPU memory breakdown and native memory tags.
- `zengine profile rdoc-capture` — trigger a RenderDoc frame capture when RenderDoc is attached.

See `tools/skills/README.md` in the engine repository for the game, playtest and domain-specific skills.

## Pitfalls

- Do not hand-edit `.meta`, `.scene` or `.prefab` files: use the commands above.
- PROJECT_LOCKED: an editor without a control server has the project open; ask the user to close it or start it with
  `zengine editor start`.
- UNREACHABLE / TIMEOUT: the editor or game is not running or busy; check `zengine editor status` and retry.
- A headless `zengine run` needs `--frames` (or `--remote`, then it runs until `zengine player stop`); it is silent
  unless `--audio` is given.
