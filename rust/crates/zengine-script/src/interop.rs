//! Native <-> managed (CoreCLR) interop tables. Port of `engine/include/zengine/Interop.h`.
//!
//! The layout of these structs is mirrored in `managed/ZEngine/Interop/NativeApi.cs` (member order and types
//! must stay identical). Only append new members at the end; never reorder.
//!
//! Every function pointer is an `Option<unsafe extern "C" fn ...>`, which has the layout of a nullable C function
//! pointer. On x64 the `CORECLR_DELEGATE_CALLTYPE` / `[Cdecl]` conventions are the C convention.

use std::ffi::{c_char, c_void};
use std::mem::{offset_of, size_of};

pub const INTEROP_VERSION: u64 = 2;

type Str = *const c_char;
type Buf = *mut c_char;

/// `NativeApi::phys_query`.
pub type PhysQueryFn = unsafe extern "C" fn(
    kind: i32,
    p0: *const f32,
    p1: *const f32,
    rot: *const f32,
    radius: f32,
    max_distance: f32,
    layer_mask: i32,
    triggers: i32,
    hit: *mut f32,
    objects: *mut u32,
    cap: i32,
) -> i32;

/// `NativeApi::phys2d_query`. `args` by kind: 0 raycast (origin xy, direction xy, distance), 1 circle cast (origin xy,
/// radius, direction xy, distance), 2 box cast (origin xy, size xy, angle, direction xy, distance), 3 every hit of a
/// raycast (as 0), 4 overlap circle (centre xy, radius), 5 overlap box (centre xy, size xy, angle), 6 overlap point
/// (xy). Casts write point xy, normal xy, distance and fraction (6 floats) to `hits` and the game object and collider
/// (2 ids) to `ids` per hit; overlaps write game objects to `ids`. Returns the number of hits or objects, which may be
/// more than the `cap` written.
pub type Phys2dQueryFn = unsafe extern "C" fn(
    kind: i32,
    args: *const f32,
    layer_mask: i32,
    triggers: i32,
    hits: *mut f32,
    ids: *mut u32,
    cap: i32,
) -> i32;

/// Functions the engine exposes to managed code. The engine fills the table (its port of `ScriptBridge.cpp`) and
/// hands it to [`crate::ScriptSystem::initialize`]; the managed side copies it during initialization.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeApi {
    /// `size_of::<NativeApi>()`; managed code refuses tables smaller than its own view.
    pub size: u64,

    // application
    pub log: Option<unsafe extern "C" fn(level: i32, message: Str)>,
    pub quit: Option<unsafe extern "C" fn()>,

    // time
    pub time_time: Option<unsafe extern "C" fn() -> f32>,
    pub time_delta_time: Option<unsafe extern "C" fn() -> f32>,
    pub time_fixed_delta_time: Option<unsafe extern "C" fn() -> f32>,
    pub time_frame_count: Option<unsafe extern "C" fn() -> i32>,
    pub time_get_scale: Option<unsafe extern "C" fn() -> f32>,
    pub time_set_scale: Option<unsafe extern "C" fn(scale: f32)>,

    // input
    pub input_key_down: Option<unsafe extern "C" fn(key: i32) -> i32>,
    pub input_key_pressed: Option<unsafe extern "C" fn(key: i32) -> i32>,
    pub input_key_released: Option<unsafe extern "C" fn(key: i32) -> i32>,
    pub input_mouse_down: Option<unsafe extern "C" fn(button: i32) -> i32>,
    pub input_mouse_pressed: Option<unsafe extern "C" fn(button: i32) -> i32>,
    pub input_mouse_released: Option<unsafe extern "C" fn(button: i32) -> i32>,
    pub input_mouse_position: Option<unsafe extern "C" fn(xy: *mut f32)>,
    pub input_mouse_delta: Option<unsafe extern "C" fn(xy: *mut f32)>,
    pub input_mouse_wheel: Option<unsafe extern "C" fn() -> f32>,
    pub screen_size: Option<unsafe extern "C" fn(wh: *mut i32)>,

    // game objects
    pub go_create: Option<unsafe extern "C" fn(name: Str, parent: u32) -> u32>,
    pub go_create_primitive: Option<unsafe extern "C" fn(kind: i32) -> u32>,
    pub go_destroy: Option<unsafe extern "C" fn(id: u32)>,
    pub go_exists: Option<unsafe extern "C" fn(id: u32) -> i32>,
    pub go_get_name: Option<unsafe extern "C" fn(id: u32, buf: Buf, cap: i32) -> i32>,
    pub go_set_name: Option<unsafe extern "C" fn(id: u32, name: Str)>,
    pub go_get_tag: Option<unsafe extern "C" fn(id: u32, buf: Buf, cap: i32) -> i32>,
    pub go_set_tag: Option<unsafe extern "C" fn(id: u32, tag: Str)>,
    pub go_get_layer: Option<unsafe extern "C" fn(id: u32) -> i32>,
    pub go_set_layer: Option<unsafe extern "C" fn(id: u32, layer: i32)>,
    pub go_get_active_self: Option<unsafe extern "C" fn(id: u32) -> i32>,
    pub go_get_active_in_hierarchy: Option<unsafe extern "C" fn(id: u32) -> i32>,
    pub go_set_active: Option<unsafe extern "C" fn(id: u32, active: i32)>,
    pub go_find: Option<unsafe extern "C" fn(name: Str) -> u32>,
    pub go_find_with_tag: Option<unsafe extern "C" fn(tag: Str) -> u32>,
    pub go_instantiate: Option<unsafe extern "C" fn(id: u32, parent: u32) -> u32>,
    pub go_component_count: Option<unsafe extern "C" fn(id: u32) -> i32>,
    pub go_component_at: Option<unsafe extern "C" fn(id: u32, index: i32) -> u32>,
    pub go_add_component: Option<unsafe extern "C" fn(id: u32, type_name: Str) -> u32>,
    pub go_add_script: Option<unsafe extern "C" fn(id: u32, script_type: Str) -> u32>,

    // components
    pub comp_get_type: Option<unsafe extern "C" fn(comp: u32, buf: Buf, cap: i32) -> i32>,
    pub comp_get_script_type: Option<unsafe extern "C" fn(comp: u32, buf: Buf, cap: i32) -> i32>,
    pub comp_get_game_object: Option<unsafe extern "C" fn(comp: u32) -> u32>,
    pub comp_destroy: Option<unsafe extern "C" fn(comp: u32)>,
    pub comp_get_enabled: Option<unsafe extern "C" fn(comp: u32) -> i32>,
    pub comp_set_enabled: Option<unsafe extern "C" fn(comp: u32, enabled: i32)>,

    // transform (addressed by owning game object)
    pub tf_get_position: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32)>,
    pub tf_set_position: Option<unsafe extern "C" fn(go: u32, xyz: *const f32)>,
    pub tf_get_local_position: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32)>,
    pub tf_set_local_position: Option<unsafe extern "C" fn(go: u32, xyz: *const f32)>,
    pub tf_get_rotation: Option<unsafe extern "C" fn(go: u32, xyzw: *mut f32)>,
    pub tf_set_rotation: Option<unsafe extern "C" fn(go: u32, xyzw: *const f32)>,
    pub tf_get_local_rotation: Option<unsafe extern "C" fn(go: u32, xyzw: *mut f32)>,
    pub tf_set_local_rotation: Option<unsafe extern "C" fn(go: u32, xyzw: *const f32)>,
    pub tf_get_local_scale: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32)>,
    pub tf_set_local_scale: Option<unsafe extern "C" fn(go: u32, xyz: *const f32)>,
    pub tf_get_lossy_scale: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32)>,
    pub tf_get_parent: Option<unsafe extern "C" fn(go: u32) -> u32>,
    pub tf_set_parent: Option<unsafe extern "C" fn(go: u32, parent: u32, keep_world: i32)>,
    pub tf_child_count: Option<unsafe extern "C" fn(go: u32) -> i32>,
    pub tf_get_child: Option<unsafe extern "C" fn(go: u32, index: i32) -> u32>,
    pub tf_sibling_index: Option<unsafe extern "C" fn(go: u32) -> i32>,

    // scene
    pub scene_load: Option<unsafe extern "C" fn(project_relative_path: Str)>,
    pub scene_object_count: Option<unsafe extern "C" fn() -> i32>,
    pub scene_object_at: Option<unsafe extern "C" fn(index: i32) -> u32>,

    // physics
    pub rb_get_velocity: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32) -> i32>,
    pub rb_set_velocity: Option<unsafe extern "C" fn(go: u32, xyz: *const f32) -> i32>,
    pub rb_get_angular_velocity: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32) -> i32>,
    pub rb_set_angular_velocity: Option<unsafe extern "C" fn(go: u32, xyz: *const f32) -> i32>,
    pub rb_add_force: Option<unsafe extern "C" fn(go: u32, xyz: *const f32, mode: i32) -> i32>,
    pub rb_add_torque: Option<unsafe extern "C" fn(go: u32, xyz: *const f32, mode: i32) -> i32>,
    /// out: distance, point(3), normal(3). Returns 1 on hit and writes the object id.
    pub phys_raycast: Option<
        unsafe extern "C" fn(
            origin: *const f32,
            dir: *const f32,
            max_distance: f32,
            out: *mut f32,
            go_id: *mut u32,
        ) -> i32,
    >,
    pub phys_get_gravity: Option<unsafe extern "C" fn(xyz: *mut f32)>,
    pub phys_set_gravity: Option<unsafe extern "C" fn(xyz: *const f32)>,

    // audio (addressed by AudioSource component id)
    pub audio_play: Option<unsafe extern "C" fn(comp: u32) -> i32>,
    pub audio_stop: Option<unsafe extern "C" fn(comp: u32)>,
    pub audio_is_playing: Option<unsafe extern "C" fn(comp: u32) -> i32>,

    /// Generic component methods (Animator.Play, SetFloat, ...). Returns 1 when handled.
    pub comp_call: Option<unsafe extern "C" fn(comp: u32, method: Str, sarg: Str, farg: f32, result: *mut f32) -> i32>,
    pub comp_query_string: Option<unsafe extern "C" fn(comp: u32, method: Str, buf: Buf, cap: i32) -> i32>,

    /// UI: 1 when the pointer is over an interactive UI element.
    pub ui_pointer_over: Option<unsafe extern "C" fn() -> i32>,

    /// Physics queries. kind: 0 raycast, 1 sphere cast, 2 overlap sphere, 3 overlap box.
    /// p0/p1: ray origin+direction or box centre+half extents; rot: optional quaternion for boxes.
    /// hit receives distance, point(3), normal(3). Casts return 1 and fill objects\[0\]; overlaps return the count.
    pub phys_query: Option<PhysQueryFn>,

    // character controller (addressed by game object)
    /// Returns collision flags, -1 if the object has no controller.
    pub cc_move: Option<unsafe extern "C" fn(go: u32, motion: *const f32) -> i32>,
    pub cc_is_grounded: Option<unsafe extern "C" fn(go: u32) -> i32>,
    pub cc_get_velocity: Option<unsafe extern "C" fn(go: u32, xyz: *mut f32)>,

    pub debug_draw_line: Option<unsafe extern "C" fn(a: *const f32, b: *const f32, rgba: *const f32, duration: f32)>,
    /// Gamepad: axis 0..5, button 0..15. Returns 0 when no controller is connected.
    pub gamepad_axis: Option<unsafe extern "C" fn(axis: i32) -> f32>,
    pub gamepad_button: Option<unsafe extern "C" fn(button: i32) -> i32>,
    pub gamepad_connected: Option<unsafe extern "C" fn() -> i32>,
    /// Editor GUI (EditorWindow.OnGUI, custom inspectors): one immediate-mode widget per call, drawn by the editor.
    /// `in`/`out` carry `count` floats; text results go to `sbuf`. Returns the widget result (clicked/changed/open),
    /// -1 outside the editor.
    pub editor_gui: Option<
        unsafe extern "C" fn(
            op: i32,
            label: Str,
            text: Str,
            input: *const f32,
            count: i32,
            out: *mut f32,
            sbuf: Buf,
            scap: i32,
        ) -> i32,
    >,
    /// Gizmo lines of the current editor frame: `count` x (a.xyz, b.xyz, rgba).
    pub gizmo_lines: Option<unsafe extern "C" fn(data: *const f32, count: i32)>,
    /// HTTP (ZEngine.Networking). `spec`: {"method","url","headers":\[[k,v\]],"timeout","redirects"}.
    pub http_begin: Option<unsafe extern "C" fn(spec: Str, body: *const u8, body_len: i32) -> i32>,
    /// 0 running, 1 done, -1 unknown; progress = [download 0..1 or -1, upload 0..1, downloaded bytes].
    pub http_poll: Option<unsafe extern "C" fn(id: i32, progress: *mut f32) -> i32>,
    /// Done requests: `info` gets {"status","kind","error","headers":\[[k,v\]]}; the body goes to `data` when it fits.
    /// Returns the body length (-1 while running or unknown).
    pub http_result:
        Option<unsafe extern "C" fn(id: i32, info: Buf, info_cap: i32, data: *mut u8, data_cap: i32) -> i32>,
    pub http_release: Option<unsafe extern "C" fn(id: i32)>,
    /// PNG/JPEG/TGA/BMP/... -> RGBA8 (top row first). Returns w*h*4 (`out` filled when it fits) or -1.
    pub decode_image:
        Option<unsafe extern "C" fn(data: *const u8, len: i32, wh: *mut i32, out: *mut u8, cap: i32) -> i32>,
    /// Compute shaders. op: 0 find kernel (s1 shader ref or path, s2 kernel), 1 set floats (s2 name), 2 set ints,
    /// 3 set buffer (ints: kernel, buffer; s2 name), 4 dispatch (ints: kernel, x, y, z), 5 create buffer (ints: count,
    /// stride), 6 set data (ints: buffer, offset), 7 get data, 8 release buffer, 9 supported, 10 thread group size
    /// (ints: kernel; out\[3\]). Returns a result value (-1/0 on failure).
    pub compute_call: Option<
        unsafe extern "C" fn(
            op: i32,
            s1: Str,
            s2: Str,
            ints: *const i32,
            n_ints: i32,
            floats: *const f32,
            n_floats: i32,
            data: *mut c_void,
            bytes: i32,
            out: *mut i32,
        ) -> i32,
    >,
    /// Transforms of many game objects at once (ECS companions), 8 floats each laid out like the C# LocalTransform:
    /// world position, world (lossy) scale x, world rotation. `state` gets 0 for dead objects, 1 active, 2 inactive in the
    /// hierarchy.
    pub tf_read_many: Option<unsafe extern "C" fn(ids: *const u32, n: i32, out: *mut f32, state: *mut u8)>,
    /// Sets world position and rotation; the local scale is multiplied by new / current world scale x.
    pub tf_write_many: Option<unsafe extern "C" fn(ids: *const u32, n: i32, data: *const f32)>,
    /// Replaces the scene's instance batches (ECS rendering). Per batch: "mesh\0material\0" in `refs` and four ints
    /// in `batches` (instance count, layer, flags: 1 cast shadows, 2 receive shadows, 0); `matrices` holds 16 floats per
    /// instance, batch after batch.
    pub render_instances:
        Option<unsafe extern "C" fn(refs: *const u8, batches: *const i32, count: i32, matrices: *const f32)>,

    // 2D bodies (addressed by game object)
    /// Linear velocity xy and angular velocity (degrees per second); zeros and 0 without a body.
    pub rb2d_get_velocity: Option<unsafe extern "C" fn(go: u32, out: *mut f32) -> i32>,
    pub rb2d_set_velocity: Option<unsafe extern "C" fn(go: u32, xy: *const f32)>,
    pub rb2d_set_angular_velocity: Option<unsafe extern "C" fn(go: u32, degrees_per_second: f32)>,
    /// Force xy at the centre of mass, or at the world point `at` (xy) when it is not null.
    pub rb2d_add_force: Option<unsafe extern "C" fn(go: u32, force: *const f32, at: *const f32, mode: i32)>,
    pub rb2d_add_torque: Option<unsafe extern "C" fn(go: u32, torque: f32, mode: i32)>,
    pub rb2d_move_position: Option<unsafe extern "C" fn(go: u32, xy: *const f32)>,
    pub rb2d_move_rotation: Option<unsafe extern "C" fn(go: u32, degrees: f32)>,
    pub phys2d_query: Option<Phys2dQueryFn>,
    /// NavMeshAgent state (component id), 18 floats: has path, remaining distance (1e30 without a destination), is
    /// stopped, path status, velocity(3), on an off-mesh link, on the navmesh, destination(3), next position(3),
    /// steering target(3). Returns 0 (and writes nothing) for other components.
    pub nav_agent_state: Option<unsafe extern "C" fn(comp: u32, out: *mut f32) -> i32>,
    /// An Animator parameter (component id, NUL-terminated name): `op` 0 sets it to `value` (floats, ints and bools
    /// alike), 1 reads it into `result`, 2 sets a trigger, 3 resets one. Returns 1 when the parameter exists.
    pub anim_param:
        Option<unsafe extern "C" fn(comp: u32, op: i32, name: *const c_char, value: f32, result: *mut f32) -> i32>,
    /// The blend shapes of a SkinnedMeshRenderer (component id). `op` 0: their count; 1: the name of shape `index`
    /// into `name` (`cap` bytes), its length; 2: the index of the NUL-terminated `name`, -1 without one; 3: the weights
    /// from `index` into `values` (at most `count`), how many; 4: sets `count` weights from `index`, how many. -1 for
    /// other components or indices out of range. Submeshes: 5 count, 6/7 get/set visibility (return value / count),
    /// 8/9 get/set material (name), 10/11 get/set tint (four floats in values).
    pub blend_shapes: Option<
        unsafe extern "C" fn(
            comp: u32,
            op: i32,
            index: i32,
            values: *mut f32,
            count: i32,
            name: *mut c_char,
            cap: i32,
        ) -> i32,
    >,
    /// Moves instances of the scene's batches (ECS rendering, the batches as `render_instances` last set them):
    /// three ints per range in `ranges` (batch, first instance, instance count), 16 floats per instance in
    /// `matrices`, range after range. 1; 0 (nothing moved) when a range is not in the batches.
    pub move_instances: Option<unsafe extern "C" fn(ranges: *const i32, count: i32, matrices: *const f32) -> i32>,
    /// The mesh of a SkinnedMeshRenderer (component id) as imported, without blend shapes and bones. `what` 0: its
    /// vertex count; 1: its index count; 2, 3: the positions or normals of the vertices from `start` on, 3 floats each,
    /// into `buffer` (room for `count` vertices); 4: the indices from `start` on, ints (room for `count`). Returns the
    /// count asked for or written; 0 without a mesh; -1 for other components or a negative start.
    pub mesh_data:
        Option<unsafe extern "C" fn(comp: u32, what: i32, start: i32, buffer: *mut c_void, count: i32) -> i32>,
    /// The sparse deformer of a SkinnedMeshRenderer (component id). `op` 0 binds one of `start` nodes to the
    /// renderer's mesh from `count` entries (`vertices[i]` follows node `nodes[i]` by `weights[i]`), 1 when bound; 1
    /// sets the position offsets of `count` nodes from `start` on from `positions` and, unless `normals` is null, their
    /// normal offsets (3 floats a node), how many nodes (0 without a deformer for the mesh); 2 removes it, 1; 3 its
    /// node count, 0 without one for the renderer's mesh. -1 for other components, lists out of range or values that
    /// are not finite.
    pub deformer: Option<
        unsafe extern "C" fn(
            comp: u32,
            op: i32,
            start: i32,
            count: i32,
            vertices: *const i32,
            nodes: *const i32,
            weights: *const f32,
            positions: *const f32,
            normals: *const f32,
        ) -> i32,
    >,
    /// Extended time getters/setters: `op` 0 unscaledDeltaTime, 1 unscaledTime, 2 fixedTime, 3 getCaptureDeltaTime,
    /// 4 setCaptureDeltaTime(`value`).
    pub time_extra: Option<unsafe extern "C" fn(op: i32, value: f32) -> f32>,
    /// Runtime flags: bit 0 = isPlaying, bit 1 = isEditor, bit 2 = isBatchMode.
    pub app_flags: Option<unsafe extern "C" fn() -> i32>,
    /// Audio listener and mixer operations: `op` 0 getMasterVolume, 1 setMasterVolume, 2 getGroupVolume,
    /// 3 setGroupVolume, 4 transitionToSnapshot, 5 setFloat, 6 getFloat. Returns 1 on success, 0 otherwise.
    pub audio_mixer: Option<unsafe extern "C" fn(op: i32, name: Str, value: f32, result: *mut f32) -> i32>,
    /// Navigation spatial queries: `kind` 0 samplePosition (`p0` pos, `max_distance`, `area_mask`), 1 raycast
    /// (`p0` src, `p1` dst, `area_mask`) -> writes `[x, y, z, distance]` to `out` and area to `status`, returns 1 on
    /// hit; 2 calculatePath (`p0` src, `p1` dst, `area_mask`) -> writes status to `status` and up to `cap` corners
    /// (3 floats each) to `out`, returns total corner count.
    pub nav_query: Option<
        unsafe extern "C" fn(
            kind: i32,
            p0: *const f32,
            p1: *const f32,
            max_distance: f32,
            area_mask: i32,
            out: *mut f32,
            cap: i32,
            status: *mut i32,
        ) -> i32,
    >,
    /// Navigation component operations (`comp`: NavMeshAgent or NavMeshSurface): `op` 0 setDestination, 1 resetPath,
    /// 2 warp, 3 move, 4 completeOffMeshLink, 5 setStopped (`flag` != 0), 6 agentPath (writes status to `status` and
    /// up to `cap` corners to `out`, returns total corner count or -1), 7 surface BuildNavMesh, 8 surface RemoveData.
    pub nav_agent_op: Option<
        unsafe extern "C" fn(
            comp: u32,
            op: i32,
            flag: i32,
            vec: *const f32,
            out: *mut f32,
            cap: i32,
            status: *mut i32,
        ) -> i32,
    >,
    /// Navigation area table: `op` 0 areaFromName (`name`) -> index or -1; 1 getAreaCost (`index`) -> writes `value`,
    /// returns 1; 2 setAreaCost (`index`, `*value`) -> 1.
    pub nav_area: Option<unsafe extern "C" fn(op: i32, index: i32, name: Str, value: *mut f32) -> i32>,
    /// AudioSource and listener pause operations: `op` 0 getListenerPause -> `*result` 0/1,
    /// 1 setListenerPause(`value != 0`), 2 getTime(`comp`) -> `*result`, 3 setTime(`comp`, `value`),
    /// 4 pause(`comp`), 5 unpause(`comp`), 6 playOneShot(`comp`, `name`, `value`),
    /// 7 playClipAtPoint(`name`, `pos[3]`, `value`).
    pub audio_source_op: Option<
        unsafe extern "C" fn(op: i32, comp: u32, name: Str, value: f32, pos: *const f32, result: *mut f32) -> i32,
    >,
    /// 2D physics state and query operations: `op` 0 isAwake(`a`), 1 setAwake(`a`, `b != 0`), 2 mass(`a`) -> `*out`,
    /// 3 setPosition(`a`, `p[2]`), 4 setRotation(`a`, `f`), 5 gravity -> `out[2]`, 6 setGravity(`p[2]`),
    /// 7 connected(`a`, `b` when `f != 0` sets connected body id, returns current id),
    /// 8 bounds(`a`) -> `out[6]` (center xyz, size xyz), 9 closestPoint(`a`, `p[2]`) -> `out[2]`,
    /// 10 ignoreLayerCollision(`a`, `b`, `f != 0`), 11 getIgnoreLayerCollision(`a`, `b`) -> 0/1,
    /// 12 getLayerCollisionMask(`a`) -> mask as i32, 13 ignoreCollision(`a`, `b`, `f != 0`).
    pub p2d_op: Option<unsafe extern "C" fn(op: i32, a: u32, b: u32, f: f32, p: *const f32, out: *mut f32) -> i32>,
    /// Fast integer/bool runtime settings: `op` 0 getTargetFrameRate, 1 setTargetFrameRate, 2 getVSync, 3 setVSync,
    /// 4 getAntiAliasing, 5 setAntiAliasing, 6 getFullscreen, 7 setFullscreen, 8 getFullscreenMode,
    /// 9 setFullscreenMode, 10 getCursorVisible, 11 setCursorVisible, 12 getCursorLock, 13 setCursorLock.
    pub runtime_state_op: Option<unsafe extern "C" fn(op: i32, value: i32) -> i32>,
    /// Sorting layer lookup: `op` 0 indexOf(`name`) -> layer index; 1 nameOf(`index`, `buf`, `cap`) -> byte length.
    pub sorting_layer_op: Option<unsafe extern "C" fn(op: i32, index: i32, name: Str, buf: Buf, cap: i32) -> i32>,
    /// Direct UI operations: `op` 0 getSelected -> go, 1 setSelected(`go`), 2 rect(`go`) -> `out[4]`,
    /// 3 screenToLocal(`go`, `aux` cam_go, `p[2]`) -> `out[2]`, 4 scrollNormalized(`go`, `p[2]`).
    pub ui_op: Option<unsafe extern "C" fn(op: i32, go: u32, aux: u32, p: *const f32, out: *mut f32) -> i32>,
    /// Interns a component property name and returns a stable non-negative key (`-1` on null/empty).
    pub prop_key: Option<unsafe extern "C" fn(name: Str) -> i32>,
    /// Reads a component property by interned `key`. `kind`: 0 float (`out_f[1]`), 1 int (`out_i[1]`),
    /// 2 bool (`out_i[1]`), 3 vec3 (`out_f[3]`), 4 color (`out_f[4]`), 5 string (`buf`/`cap`, returns length or -1).
    pub prop_get_k: Option<
        unsafe extern "C" fn(
            comp: u32,
            key: i32,
            kind: i32,
            out_f: *mut f32,
            out_i: *mut i32,
            buf: Buf,
            cap: i32,
        ) -> i32,
    >,
    /// Writes a component property by interned `key`. `kind`: 0 float (`val_f[0]`), 1 int (`val_i`),
    /// 2 bool (`val_i`), 3 vec3 (`val_f[3]`), 4 color (`val_f[4]`), 5 string (`s`).
    pub prop_set_k:
        Option<unsafe extern "C" fn(comp: u32, key: i32, kind: i32, val_f: *const f32, val_i: i32, s: Str) -> i32>,
    /// Interns an engine service name and returns a stable non-negative key (`-1` on null/empty or table full).
    pub service_key: Option<unsafe extern "C" fn(name: Str) -> i32>,
    /// Calls an engine service by interned `key`. Returns 0 when unknown, 1 for numbers and short strings, or
    /// `len + 1` for long string replies.
    pub service_k:
        Option<unsafe extern "C" fn(key: i32, a1: Str, a2: Str, f: f32, result: *mut f32, sbuf: Buf, scap: i32) -> i32>,
    /// Global shader state: `op` 0 setGlobalFloat(`name`, `v[0]`), 1 setGlobalVector(`name`, `v[4]`),
    /// 2 setGlobalColor(`name`, `v[4]`), 3 setGlobalTexture(`name`, `tex`), 4 enableKeyword(`name`),
    /// 5 disableKeyword(`name`), 6 isKeywordEnabled(`name`) -> 0/1.
    pub shader_op: Option<unsafe extern "C" fn(op: i32, name: Str, v: *const f32, tex: Str, out: *mut f32) -> i32>,
    /// Scene manager operations: `op` 0 count (build), 1 loadedCount, 2 activeHandle, 3 setActive(`index`) -> 0/1,
    /// 4 indexOfPath(`path`) -> index or -1, 5 pendingCount, 6 loadAdditive(`path`), 7 unload(`path`),
    /// 8 pathByIndex(`index`) -> length in `buf` or -1, 9 loadedPathAt(`index`), 10 loadedNameAt(`index`),
    /// 11 loadedHandleAt(`index`) -> handle or -1, 12 activePath -> length, 13 activeName -> length.
    pub scene_op: Option<unsafe extern "C" fn(op: i32, index: i32, path: Str, buf: Buf, cap: i32) -> i32>,
    /// Native Rust ECS (`zengine-ecs`) bridge: worlds, types, entities, components, queries, ECB, events, and companions.
    pub ecs_op: Option<
        unsafe extern "C" fn(
            op: i32,
            world_id: i32,
            a: i64,
            b: i64,
            name: Str,
            in_ptr: *const u8,
            in_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
        ) -> i64,
    >,
    /// Binary payload bridge for zero-JSON / zero-Base64 paths (runtime mesh upload, binary ID queries,
    /// timeline directors, ParticleSystem.Emit, MaterialPropertyBlock checks).
    pub binary_op: Option<
        unsafe extern "C" fn(
            op: i32,
            s1: Str,
            s2: Str,
            in_ptr: *const u8,
            in_len: i32,
            out_ptr: *mut u8,
            out_cap: i32,
        ) -> i32,
    >,
    /// Native-allocated reply for non-idempotent or arbitrarily large payloads. `op` 0 = single-execution editor
    /// service (`a1` = "editor.*", `a2`/`a3` = args, returns UTF-8 byte length or -1); `op` 1 = raw VFS binary read
    /// (`a1` = path, returns byte length or -1). When the returned length is > 0, `*out_ptr` and `*out_cap` hold an
    /// owned buffer that the caller must release with [`Self::free_buf`].
    pub alloc_reply: Option<
        unsafe extern "C" fn(op: i32, a1: Str, a2: Str, a3: Str, out_ptr: *mut *mut u8, out_cap: *mut i32) -> i32,
    >,
    /// Releases a buffer returned by [`Self::alloc_reply`].
    pub free_buf: Option<unsafe extern "C" fn(ptr: *mut u8, len: i32, cap: i32)>,
}

impl NativeApi {
    /// A table with `size` set and every function missing; the engine fills in the functions it provides.
    /// Managed code calls any of them, so a table handed to the runtime must be complete.
    pub const fn new() -> Self {
        // SAFETY: every member is a `u64` or an `Option` of a function pointer, for which all-zero bytes are valid
        // (`None`).
        let mut api: Self = unsafe { std::mem::zeroed() };
        api.size = size_of::<Self>() as u64;
        api
    }
}

impl Default for NativeApi {
    fn default() -> Self {
        Self::new()
    }
}

/// Physics event kinds delivered to scripts.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicsMessage {
    CollisionEnter = 0,
    CollisionExit = 1,
    TriggerEnter = 2,
    TriggerExit = 3,
    CollisionStay = 4,
    TriggerStay = 5,
}

/// Messages sent from native to managed script instances.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScriptMessage {
    Awake = 0,
    OnEnable = 1,
    Start = 2,
    Update = 3,
    LateUpdate = 4,
    FixedUpdate = 5,
    OnDisable = 6,
    OnDestroy = 7,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UitkEventData {
    pub handle: u32,
    pub target: u32,
    pub event_type: i32,
    pub phase: i32,
    pub button: i32,
    pub clicks: i32,
    pub mods: i32,
    pub key: i32,
    pub character: u32,
    pub trickle: i32,
    pub pos: [f32; 2],
    pub local: [f32; 2],
    pub delta: [f32; 2],
    pub rect: [f32; 4],
}

/// Functions managed code exposes to the engine (filled in by ZEngine.dll at startup).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ManagedApi {
    pub size: u64,

    /// Creates the managed instance for a script component; returns an opaque handle (0 on failure).
    pub create_script: Option<unsafe extern "C" fn(go_id: u32, comp_id: u32, type_name: Str) -> isize>,
    pub apply_fields: Option<unsafe extern "C" fn(handle: isize, json: Str)>,
    pub invoke: Option<unsafe extern "C" fn(handle: isize, message: i32) -> i32>,
    pub destroy_script: Option<unsafe extern "C" fn(handle: isize)>,
    pub get_fields: Option<unsafe extern "C" fn(handle: isize, buf: Buf, cap: i32) -> i32>,

    pub load_scripts: Option<unsafe extern "C" fn(dll_path: Str) -> i32>,
    pub unload_scripts: Option<unsafe extern "C" fn()>,
    /// Compiles every .cs under `source_dir` into `out_dll`. Returns 1 on success.
    pub compile_scripts:
        Option<unsafe extern "C" fn(source_dir: Str, out_dll: Str, diagnostics: Buf, diagnostics_cap: i32) -> i32>,
    pub list_script_types: Option<unsafe extern "C" fn(buf: Buf, cap: i32) -> i32>,
    pub describe_type: Option<unsafe extern "C" fn(type_name: Str, buf: Buf, cap: i32) -> i32>,
    pub shutdown: Option<unsafe extern "C" fn()>,

    /// data: normal(3), point(3), relativeVelocity(3)
    pub invoke_collision:
        Option<unsafe extern "C" fn(handle: isize, kind: i32, other_go: u32, data: *const f32) -> i32>,

    /// UI events: kind 0 = click, 1 = value changed (value carries the new value)
    pub invoke_event: Option<unsafe extern "C" fn(comp: u32, kind: i32, value: f32) -> i32>,

    /// Compiles all script assemblies of a project (asmdef-aware). optionsJson:
    /// {"projectRoot", "outDir", "platform": "Editor" | "WindowsStandalone64", "defines": [...]}. Returns 1 on success.
    pub compile_project: Option<unsafe extern "C" fn(options_json: Str, diagnostics: Buf, diagnostics_cap: i32) -> i32>,

    /// Test runner: JSON command in, JSON reply out (returns the reply length; re-read with {"cmd":"fetch"} if it
    /// did not fit). Commands: list, start, step, cancel, report.
    pub test_command: Option<unsafe extern "C" fn(json: Str, reply: Buf, reply_cap: i32) -> i32>,

    /// Generic JSON commands (typeInfo, runtimeInit, lifecycle, ...); returns the reply length.
    pub call: Option<unsafe extern "C" fn(json: Str, reply: Buf, reply_cap: i32) -> i32>,

    /// Per-frame work of the managed runtime without a JSON round trip: phase 0 = input actions (before Update),
    /// 1 = timelines and playable graphs (dt = scaled delta time).
    pub frame_update: Option<unsafe extern "C" fn(phase: i32, dt: f32)>,

    /// Bit (1 << ScriptMessage) per message the instance's class implements (Update is always set: coroutines and
    /// scheduled calls run with it).
    pub message_mask: Option<unsafe extern "C" fn(handle: isize) -> i32>,
    /// An animation event on the scripts of `go` (parameter chosen by the method signature). Returns 1 when a method
    /// ran.
    pub animation_event: Option<
        unsafe extern "C" fn(
            go: u32,
            function: Str,
            string_parameter: Str,
            float_parameter: f32,
            int_parameter: i32,
            time: f32,
        ) -> i32,
    >,
    /// Editor frame (the "editorTick" command without JSON). flags: 1 selection, 2 hierarchy, 4 project changed.
    /// Writes {"windows":[...]} to reply and returns its length; 0 when no script windows are open.
    pub editor_tick: Option<unsafe extern "C" fn(flags: i32, reply: Buf, reply_cap: i32) -> i32>,
    /// Invokes a lifecycle message (Update/LateUpdate/FixedUpdate) on a batch of handles in one FFI crossing.
    pub invoke_batch: Option<unsafe extern "C" fn(handles: *const isize, count: i32, message: i32) -> i32>,
    /// Pushes the per-frame Time and Screen snapshot to managed code so `Time.*` and `Screen.*` reads take zero FFI.
    pub sync_frame_state: Option<unsafe extern "C" fn(floats: *const f32, ints: *const i32)>,
    /// Dispatches a UI Toolkit event without JSON serialization for non-Change events.
    /// `prev_json` / `new_json` are optional NUL-terminated JSON strings only used for `Change` events.
    /// Return bitmask: bit 0 = stop propagation, bit 1 = prevent default.
    pub uitk_event: Option<unsafe extern "C" fn(data: *const UitkEventData, prev_json: Str, new_json: Str) -> i32>,
    /// ListView callbacks without JSON: op 0 = makeItem (returns handle), 1 = bindItem, 2 = selectionChanged, 3 = itemsChosen.
    pub uitk_list_op:
        Option<unsafe extern "C" fn(op: i32, handle: u32, item: u32, index: i32, sel: *const i32, sel_len: i32) -> u32>,
}

impl ManagedApi {
    /// An empty table (`size` set, no functions): what the runtime hands to `NativeEntry.Initialize` to fill.
    pub const fn new() -> Self {
        // SAFETY: as for `NativeApi::new`.
        let mut api: Self = unsafe { std::mem::zeroed() };
        api.size = size_of::<Self>() as u64;
        api
    }
}

impl Default for ManagedApi {
    fn default() -> Self {
        Self::new()
    }
}

// ---- layout checks (64-bit: Interop.h with 8-byte pointers) ------------------------------------------------------

const P: usize = size_of::<usize>();
const _: () = assert!(size_of::<Option<unsafe extern "C" fn()>>() == P);
// The u64 size field aligns the table to 8: an odd count of 4-byte pointers (wasm32) rounds up.
const _: () = assert!(size_of::<NativeApi>() == (8 + 133 * P).next_multiple_of(8));
const _: () = assert!(size_of::<ManagedApi>() == (8 + 24 * P).next_multiple_of(8));
const _: () = assert!(size_of::<UitkEventData>() == 80);
const _: () = assert!(offset_of!(NativeApi, log) == 8);
const _: () = assert!(offset_of!(NativeApi, time_time) == 8 + 2 * P);
const _: () = assert!(offset_of!(NativeApi, input_key_down) == 8 + 8 * P);
const _: () = assert!(offset_of!(NativeApi, go_create) == 8 + 18 * P);
const _: () = assert!(offset_of!(NativeApi, comp_get_type) == 8 + 38 * P);
const _: () = assert!(offset_of!(NativeApi, tf_get_position) == 8 + 44 * P);
const _: () = assert!(offset_of!(NativeApi, scene_load) == 8 + 60 * P);
const _: () = assert!(offset_of!(NativeApi, rb_get_velocity) == 8 + 63 * P);
const _: () = assert!(offset_of!(NativeApi, audio_play) == 8 + 72 * P);
const _: () = assert!(offset_of!(NativeApi, comp_call) == 8 + 75 * P);
const _: () = assert!(offset_of!(NativeApi, ui_pointer_over) == 8 + 77 * P);
const _: () = assert!(offset_of!(NativeApi, phys_query) == 8 + 78 * P);
const _: () = assert!(offset_of!(NativeApi, cc_move) == 8 + 79 * P);
const _: () = assert!(offset_of!(NativeApi, debug_draw_line) == 8 + 82 * P);
const _: () = assert!(offset_of!(NativeApi, editor_gui) == 8 + 86 * P);
const _: () = assert!(offset_of!(NativeApi, http_begin) == 8 + 88 * P);
const _: () = assert!(offset_of!(NativeApi, compute_call) == 8 + 93 * P);
const _: () = assert!(offset_of!(NativeApi, tf_write_many) == 8 + 95 * P);
const _: () = assert!(offset_of!(NativeApi, render_instances) == 8 + 96 * P);
const _: () = assert!(offset_of!(NativeApi, rb2d_get_velocity) == 8 + 97 * P);
const _: () = assert!(offset_of!(NativeApi, nav_agent_state) == 8 + 105 * P);
const _: () = assert!(offset_of!(NativeApi, anim_param) == 8 + 106 * P);
const _: () = assert!(offset_of!(NativeApi, blend_shapes) == 8 + 107 * P);
const _: () = assert!(offset_of!(NativeApi, move_instances) == 8 + 108 * P);
const _: () = assert!(offset_of!(NativeApi, mesh_data) == 8 + 109 * P);
const _: () = assert!(offset_of!(NativeApi, deformer) == 8 + 110 * P);
const _: () = assert!(offset_of!(NativeApi, time_extra) == 8 + 111 * P);
const _: () = assert!(offset_of!(NativeApi, app_flags) == 8 + 112 * P);
const _: () = assert!(offset_of!(NativeApi, audio_mixer) == 8 + 113 * P);
const _: () = assert!(offset_of!(NativeApi, nav_query) == 8 + 114 * P);
const _: () = assert!(offset_of!(NativeApi, nav_agent_op) == 8 + 115 * P);
const _: () = assert!(offset_of!(NativeApi, nav_area) == 8 + 116 * P);
const _: () = assert!(offset_of!(NativeApi, audio_source_op) == 8 + 117 * P);
const _: () = assert!(offset_of!(NativeApi, p2d_op) == 8 + 118 * P);
const _: () = assert!(offset_of!(NativeApi, runtime_state_op) == 8 + 119 * P);
const _: () = assert!(offset_of!(NativeApi, sorting_layer_op) == 8 + 120 * P);
const _: () = assert!(offset_of!(NativeApi, ui_op) == 8 + 121 * P);
const _: () = assert!(offset_of!(NativeApi, prop_key) == 8 + 122 * P);
const _: () = assert!(offset_of!(NativeApi, prop_get_k) == 8 + 123 * P);
const _: () = assert!(offset_of!(NativeApi, prop_set_k) == 8 + 124 * P);
const _: () = assert!(offset_of!(NativeApi, service_key) == 8 + 125 * P);
const _: () = assert!(offset_of!(NativeApi, service_k) == 8 + 126 * P);
const _: () = assert!(offset_of!(NativeApi, shader_op) == 8 + 127 * P);
const _: () = assert!(offset_of!(NativeApi, scene_op) == 8 + 128 * P);
const _: () = assert!(offset_of!(NativeApi, ecs_op) == 8 + 129 * P);
const _: () = assert!(offset_of!(NativeApi, binary_op) == 8 + 130 * P);
const _: () = assert!(offset_of!(NativeApi, alloc_reply) == 8 + 131 * P);
const _: () = assert!(offset_of!(NativeApi, free_buf) == 8 + 132 * P);
const _: () = assert!(offset_of!(ManagedApi, create_script) == 8);
const _: () = assert!(offset_of!(ManagedApi, shutdown) == 8 + 10 * P);
const _: () = assert!(offset_of!(ManagedApi, compile_project) == 8 + 13 * P);
const _: () = assert!(offset_of!(ManagedApi, call) == 8 + 15 * P);
const _: () = assert!(offset_of!(ManagedApi, editor_tick) == 8 + 19 * P);
const _: () = assert!(offset_of!(ManagedApi, invoke_batch) == 8 + 20 * P);
const _: () = assert!(offset_of!(ManagedApi, sync_frame_state) == 8 + 21 * P);
const _: () = assert!(offset_of!(ManagedApi, uitk_event) == 8 + 22 * P);
const _: () = assert!(offset_of!(ManagedApi, uitk_list_op) == 8 + 23 * P);
const _: () = assert!(size_of::<PhysicsMessage>() == 4 && size_of::<ScriptMessage>() == 4);
