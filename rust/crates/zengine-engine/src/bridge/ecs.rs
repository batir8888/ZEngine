//! Native Rust ECS (`zengine-ecs`) bridge for C# `ZEngine.Entities` via `NativeApi::ecs_op`.

use std::ffi::{CStr, c_char};
use std::ptr;

use zengine_core::ObjectId;
use zengine_ecs::{ComponentKind, Entity, EntityQueryDesc, QueryOptions, RenderMeshDesc};
use zengine_script::NativeApi;

use super::bridge;

unsafe fn read_cstr<'a>(p: *const c_char) -> &'a str {
    if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("") }
}

unsafe fn copy_str(s: &str, buf: *mut c_char, cap: i32) -> i32 {
    let bytes = s.as_bytes();
    if !buf.is_null() && cap > 0 {
        let n = bytes.len().min((cap - 1) as usize);
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n);
            *buf.add(n) = 0;
        }
    }
    bytes.len() as i32
}

#[inline]
fn pack_entity(e: Entity) -> i64 {
    ((e.index as u32 as u64) | ((e.version as u32 as u64) << 32)) as i64
}

#[inline]
fn unpack_entity(v: i64) -> Entity {
    let u = v as u64;
    Entity::new((u & 0xFFFF_FFFF) as u32 as i32, (u >> 32) as u32 as i32)
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn ecs_op(
    op: i32,
    world_id: i32,
    a: i64,
    b: i64,
    name: *const c_char,
    in_ptr: *const u8,
    in_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i64 {
    bridge("ecs_op", 0, |e| {
        let mut ecs = e.ecs().borrow_mut();
        match op {
            // 0: WORLD_CREATE(name) -> world_id
            0 => {
                let n = unsafe { read_cstr(name) };
                ecs.create_world(if n.is_empty() { "World" } else { n }) as i64
            }
            // 1: WORLD_DESTROY(world_id)
            1 => {
                ecs.destroy_world(world_id);
                1
            }
            // 2: WORLD_ENSURE_DEFAULT() -> default_world_id
            2 => ecs.ensure_default_world() as i64,
            // 3: WORLD_ENTITY_COUNT(world_id) -> count
            3 => ecs.world(world_id).map_or(0, |w| w.entity_count() as i64),
            // 4: WORLD_STRUCTURAL_VERSION(world_id) -> structural_version
            4 => ecs.world(world_id).map_or(0, |w| w.structural_version as i64),
            // 5: WORLD_GLOBAL_VERSION(world_id, a=bump) -> global_version
            5 => ecs
                .world_mut(world_id)
                .map_or(0, |w| if a != 0 { w.bump_version() as i64 } else { w.global_version as i64 }),

            // 10: REGISTER_TYPE(world_id, name, a=kind|(enableable<<8), b=size_in_chunk|(element_size<<32)) -> type_index
            10 => {
                let Some(w) = ecs.world_mut(world_id) else { return -1 };
                let n = unsafe { read_cstr(name) };
                let kind = ComponentKind::from_u8((a & 0xFF) as u8).unwrap_or(ComponentKind::Unmanaged);
                let enableable = ((a >> 8) & 1) != 0;
                let size_in_chunk = (b & 0xFFFF_FFFF) as i32;
                let element_size = ((b as u64) >> 32) as i32;
                w.registry.register_raw(n, kind, size_in_chunk, element_size, 8, enableable) as i64
            }
            // 11: BUILTIN_TYPES(world_id, out_ptr=i32[7]) -> 7
            11 => {
                let Some(w) = ecs.world(world_id) else { return 0 };
                if out_ptr.is_null() || out_cap < 7 {
                    return 0;
                }
                let bt = w.builtin();
                let arr = [
                    bt.local_transform,
                    bt.local_to_world,
                    bt.parent,
                    bt.companion_link,
                    bt.disabled,
                    bt.prefab,
                    bt.render_mesh,
                ];
                unsafe { ptr::copy_nonoverlapping(arr.as_ptr(), out_ptr as *mut i32, 7) };
                7
            }

            // 20: CREATE_ENTITY(world_id, in_ptr=*const i32 types, in_len=count) -> packed Entity
            20 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let types = if !in_ptr.is_null() && in_len > 0 {
                    unsafe { std::slice::from_raw_parts(in_ptr as *const i32, in_len as usize) }
                } else {
                    &[]
                };
                pack_entity(w.create_entity(types))
            }
            // 21: DESTROY_ENTITY(world_id, a=packed_entity) -> 0/1
            21 => ecs.world_mut(world_id).is_some_and(|w| w.destroy_entity(unpack_entity(a))) as i64,
            // 22: ENTITY_EXISTS(world_id, a=packed_entity) -> 0/1
            22 => ecs.world(world_id).is_some_and(|w| w.exists(unpack_entity(a))) as i64,
            // 23: ADD_COMPONENT(world_id, a=entity, b=type_index) -> 0/1
            23 => ecs.world_mut(world_id).is_some_and(|w| w.add_component(unpack_entity(a), b as i32)) as i64,
            // 24: REMOVE_COMPONENT(world_id, a=entity, b=type_index) -> 0/1
            24 => ecs.world_mut(world_id).is_some_and(|w| w.remove_component(unpack_entity(a), b as i32)) as i64,
            // 25: HAS_COMPONENT(world_id, a=entity, b=type_index) -> 0/1
            25 => ecs.world(world_id).is_some_and(|w| w.has_component(unpack_entity(a), b as i32)) as i64,
            // 26: GET_COMPONENT_PTR(world_id, a=entity, b=type_index|(mark_write<<32)) -> ptr as i64
            26 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let ti = (b & 0xFFFF_FFFF) as i32;
                let mark_write = ((b as u64) >> 32) != 0;
                w.get_component_ptr(unpack_entity(a), ti, mark_write) as usize as i64
            }
            // 27: SET_COMPONENT_RAW(world_id, a=entity, b=type_index, in_ptr, in_len) -> 0/1
            27 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                if in_ptr.is_null() || in_len <= 0 {
                    return 0;
                }
                let data = unsafe { std::slice::from_raw_parts(in_ptr, in_len as usize) };
                w.set_component_raw(unpack_entity(a), b as i32, data) as i64
            }
            // 28: IS_ENABLED(world_id, a=entity, b=type_index) -> 0/1
            28 => ecs.world(world_id).is_some_and(|w| w.is_component_enabled(unpack_entity(a), b as i32)) as i64,
            // 29: SET_ENABLED(world_id, a=entity, b=type_index|(enabled<<32)) -> 0/1
            29 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let ti = (b & 0xFFFF_FFFF) as i32;
                let en = ((b as u64) >> 32) != 0;
                w.set_component_enabled(unpack_entity(a), ti, en) as i64
            }
            // 30: SET_SHARED(world_id, a=entity, b=type_index|(shared_val<<32)) -> 0/1
            30 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let ti = (b & 0xFFFF_FFFF) as i32;
                let sval = ((b as u64) >> 32) as i32;
                w.set_shared_component(unpack_entity(a), ti, sval) as i64
            }
            // 31: GET_SHARED(world_id, a=entity, b=type_index) -> shared_val or -1
            31 => ecs
                .world(world_id)
                .and_then(|w| w.get_shared_component(unpack_entity(a), b as i32))
                .map_or(-1, i64::from),
            // 32: SET_NAME(world_id, a=entity, name) -> 1
            32 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let n = unsafe { read_cstr(name) };
                w.set_name(unpack_entity(a), n);
                1
            }
            // 33: GET_NAME(world_id, a=entity, out_ptr, out_cap) -> byte length
            33 => {
                let Some(w) = ecs.world(world_id) else { return 0 };
                let n = w.get_name(unpack_entity(a)).unwrap_or("");
                unsafe { copy_str(n, out_ptr as *mut c_char, out_cap) as i64 }
            }
            // 34: APPEND_BUFFER(world_id, a=entity, b=type_index, in_ptr, in_len) -> 0/1
            34 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                if in_ptr.is_null() || in_len <= 0 {
                    return 0;
                }
                let data = unsafe { std::slice::from_raw_parts(in_ptr, in_len as usize) };
                w.append_buffer_raw(unpack_entity(a), b as i32, data) as i64
            }

            // 40: QUERY_CREATE(world_id, in_ptr=i32[6 + all + any + none], in_len=i32 count) -> query_id
            40 => {
                let Some(w) = ecs.world_mut(world_id) else { return -1 };
                if in_ptr.is_null() || in_len < 6 {
                    return -1;
                }
                let ints = unsafe { std::slice::from_raw_parts(in_ptr as *const i32, in_len as usize) };
                let all_n = ints[0].max(0) as usize;
                let any_n = ints[1].max(0) as usize;
                let none_n = ints[2].max(0) as usize;
                let opts = QueryOptions(ints[3] as u32);
                let shared_filter = if ints[4] >= 0 { Some((ints[4], ints[5])) } else { None };
                if 6 + all_n + any_n + none_n > ints.len() {
                    return -1;
                }
                let all = ints[6..6 + all_n].to_vec();
                let any = ints[6 + all_n..6 + all_n + any_n].to_vec();
                let none = ints[6 + all_n + any_n..6 + all_n + any_n + none_n].to_vec();
                w.create_query(EntityQueryDesc { all, any, none, shared_filter, options: opts }) as i64
            }
            // 41: QUERY_DESTROY(world_id, a=query_id)
            41 => {
                if let Some(w) = ecs.world_mut(world_id) {
                    w.destroy_query(a as i32);
                }
                1
            }
            // 42: QUERY_ENTITY_COUNT(world_id, a=query_id) -> count
            42 => ecs.world_mut(world_id).map_or(0, |w| w.query_entity_count(a as i32) as i64),
            // 43: QUERY_CHUNKS(world_id, a=query_id, out_ptr=*mut *mut Chunk, out_cap=max_ptrs) -> total chunk count
            43 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let chunks = w.query_chunks(a as i32);
                if !out_ptr.is_null() && out_cap > 0 {
                    let n = chunks.len().min(out_cap as usize);
                    unsafe {
                        ptr::copy_nonoverlapping(chunks.as_ptr(), out_ptr as *mut *mut zengine_ecs::Chunk, n);
                    }
                }
                chunks.len() as i64
            }

            // 50: LINK_GO(world_id, a=go_id, b=existing_entity_or_0) -> packed Entity
            50 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let existing = if b != 0 { Some(unpack_entity(b)) } else { None };
                let scene = e.scene().borrow();
                pack_entity(w.link_game_object(&scene, a as ObjectId, existing))
            }
            // 51: UNLINK_GO(world_id, a=go_id) -> packed Entity or 0
            51 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                w.unlink_game_object(a as ObjectId).map_or(0, pack_entity)
            }
            // 52: ENTITY_OF_GO(world_id, a=go_id) -> packed Entity or 0
            52 => ecs.world(world_id).and_then(|w| w.entity_of_game_object(a as ObjectId)).map_or(0, pack_entity),
            // 53: GO_OF_ENTITY(world_id, a=entity) -> go_id or 0
            53 => ecs.world(world_id).and_then(|w| w.game_object_of_entity(unpack_entity(a))).map_or(0, i64::from),
            // 54: CONVERT_GO_TO_ENTITY(world_id, a=go_id, b=destroy_go) -> packed Entity
            54 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let mut scene = e.scene().borrow_mut();
                pack_entity(w.convert_game_object_to_entity(&mut scene, a as ObjectId, b != 0))
            }
            // 55: HYDRATE_ENTITY_TO_GO(world_id, a=entity, name=optional) -> go_id or 0
            55 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let n = unsafe { read_cstr(name) };
                let override_name = if n.is_empty() { None } else { Some(n) };
                let mut scene = e.scene().borrow_mut();
                w.hydrate_entity_to_game_object(&mut scene, unpack_entity(a), override_name).map_or(0, i64::from)
            }
            // 56: SET_RENDER_MESH(world_id, a=entity, b=layer|(cast<<16)|(recv<<17), in_ptr="mesh\0material\0", in_len)
            56 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                let (mesh, material) = if !in_ptr.is_null() && in_len > 0 {
                    let bytes = unsafe { std::slice::from_raw_parts(in_ptr, in_len as usize) };
                    let mut parts = bytes.split(|&c| c == 0);
                    let m = parts.next().and_then(|s| std::str::from_utf8(s).ok()).unwrap_or("").to_owned();
                    let mat = parts.next().and_then(|s| std::str::from_utf8(s).ok()).unwrap_or("").to_owned();
                    (m, mat)
                } else {
                    (String::new(), String::new())
                };
                let layer = (b & 0xFFFF) as i16 as i32;
                let cast_shadows = ((b >> 16) & 1) != 0;
                let receive_shadows = ((b >> 17) & 1) != 0;
                w.set_render_mesh(
                    unpack_entity(a),
                    RenderMeshDesc { mesh, material, layer, cast_shadows, receive_shadows },
                ) as i64
            }
            // 57: UPDATE_TRANSFORMS(world_id, a=since_version)
            57 => {
                if let Some(w) = ecs.world_mut(world_id) {
                    w.update_transforms(a as u32);
                }
                1
            }
            // 58: SYNC_RENDER_BATCHES(world_id)
            58 => {
                if let Some(w) = ecs.world_mut(world_id) {
                    let mut scene = e.scene().borrow_mut();
                    w.sync_render_batches(&mut scene);
                }
                1
            }

            // 60: EVENT_SEND(world_id, a=type_index, in_ptr, in_len) -> 1
            60 => {
                let Some(w) = ecs.world_mut(world_id) else { return 0 };
                if in_ptr.is_null() || in_len <= 0 {
                    return 0;
                }
                let data = unsafe { std::slice::from_raw_parts(in_ptr, in_len as usize) };
                w.events.send_raw(a as i32, data);
                1
            }
            // 61: EVENT_READ(world_id, a=type_index, b=0 current / 1 previous, out_ptr, out_cap) -> total byte len
            61 => {
                let Some(w) = ecs.world(world_id) else { return 0 };
                let (bytes, _) = if b == 0 { w.events.current_raw(a as i32) } else { w.events.previous_raw(a as i32) };
                if !out_ptr.is_null() && out_cap > 0 && !bytes.is_empty() {
                    let n = bytes.len().min(out_cap as usize);
                    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n) };
                }
                bytes.len() as i64
            }
            // 62: EVENT_STEP_FRAME(world_id)
            62 => {
                if let Some(w) = ecs.world_mut(world_id) {
                    w.events.step_frame();
                }
                1
            }

            _ => -1,
        }
    })
}

pub(super) fn fill(a: &mut NativeApi) {
    a.ecs_op = Some(ecs_op);
}
