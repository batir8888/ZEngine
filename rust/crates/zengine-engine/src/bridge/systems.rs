//! Audio sources, generic component methods (particle systems, animators), skinned meshes from scripts and the UI
//! pointer state.

use std::ffi::{c_char, c_void};

use zengine_math::{Color, Vec3};
use zengine_scene::components::{
    Animator, Cloth, EmitterTransform, ParticleSystem, SkinnedMeshRenderer, VertexDeformer,
};
use zengine_script::NativeApi;

use super::{atoi, bridge, copy_str, cstr_cow, scan_f32, text, write};

unsafe extern "C" fn audio_play(comp: u32) -> i32 {
    bridge("audio_play", 0, |e| {
        let scene = e.scene().borrow();
        let db = e.db().borrow();
        e.audio().borrow_mut().play(&scene, &db, comp) as i32
    })
}
unsafe extern "C" fn audio_stop(comp: u32) {
    bridge("audio_stop", (), |e| e.audio().borrow_mut().stop(comp))
}
unsafe extern "C" fn audio_is_playing(comp: u32) -> i32 {
    bridge("audio_is_playing", 0, |e| e.audio().borrow().is_playing(comp) as i32)
}
unsafe extern "C" fn audio_mixer(op: i32, name: *const c_char, value: f32, result: *mut f32) -> i32 {
    bridge("audio_mixer", 0, |e| {
        let key = if name.is_null() {
            ""
        } else {
            // SAFETY: NUL-terminated UTF-8 from managed code.
            unsafe { std::ffi::CStr::from_ptr(name) }.to_str().unwrap_or("")
        };
        let put = |x: f32| {
            // SAFETY: one float or null.
            unsafe { write(result, &[x]) };
            1
        };
        match op {
            0 => put(e.audio().borrow().master_volume()),
            1 => {
                e.audio().borrow_mut().set_master_volume(value);
                1
            }
            2 => put(e.audio().borrow().group_volume(key)),
            3 => {
                e.audio().borrow_mut().set_group_volume(key, value);
                1
            }
            4 => e.audio().borrow_mut().transition_to_snapshot(key, value) as i32,
            5 => e.audio().borrow_mut().set_mixer_value(key, value) as i32,
            6 => e.audio().borrow().get_mixer_value(key).map_or(0, put),
            _ => 0,
        }
    })
}

unsafe extern "C" fn audio_source_op(
    op: i32,
    comp: u32,
    name: *const c_char,
    value: f32,
    pos: *const f32,
    result: *mut f32,
) -> i32 {
    bridge("audio_source_op", 0, |e| {
        let key = if name.is_null() {
            ""
        } else {
            // SAFETY: NUL-terminated UTF-8 from managed code.
            unsafe { std::ffi::CStr::from_ptr(name) }.to_str().unwrap_or("")
        };
        let put = |x: f32| {
            // SAFETY: one float or null.
            unsafe { write(result, &[x]) };
            1
        };
        match op {
            0 => put(if e.audio().borrow().listener_pause() { 1.0 } else { 0.0 }),
            1 => {
                e.audio().borrow_mut().set_listener_pause(value != 0.0);
                1
            }
            2 => put(e.audio().borrow().playback_time(comp)),
            3 => {
                e.audio().borrow_mut().set_playback_time(comp, value);
                1
            }
            4 => {
                e.audio().borrow_mut().pause(comp);
                1
            }
            5 => {
                e.audio().borrow_mut().unpause(comp);
                1
            }
            6 => e.audio().borrow_mut().play_one_shot(&e.scene().borrow(), &e.db().borrow(), comp, key, value) as i32,
            7 => {
                if pos.is_null() {
                    return 0;
                }
                // SAFETY: caller provides 3 floats.
                let p = unsafe { std::slice::from_raw_parts(pos, 3) };
                e.audio().borrow_mut().play_clip_at_point(&e.db().borrow(), key, Vec3::new(p[0], p[1], p[2]), value)
                    as i32
            }
            _ => 0,
        }
    })
}

/// Animator.Play, SetFloat, ParticleSystem.Emit, ... Returns 1 when the method was handled; numbers go to `result`.
unsafe extern "C" fn comp_call(
    comp: u32,
    method: *const c_char,
    sarg: *const c_char,
    farg: f32,
    result: *mut f32,
) -> i32 {
    bridge("comp_call", 0, |e| {
        if method.is_null() {
            return 0;
        }
        // SAFETY: NUL-terminated strings.
        let (m, s) = unsafe { (cstr_cow(method), cstr_cow(sarg)) };
        let m = m.as_ref();
        let s = s.as_ref();
        let ret = |v: f32| {
            // SAFETY: one float.
            unsafe { write(result, &[v]) };
            1
        };
        let (is_particles, is_animator, is_cloth, owner) = {
            let scene = e.scene().borrow();
            let Some(c) = scene.component(comp) else { return 0 };
            (c.data.is::<ParticleSystem>(), c.data.is::<Animator>(), c.data.is::<Cloth>(), c.owner)
        };
        if is_cloth {
            if m == "ParticleCount" {
                return ret(e.cloth().borrow().particle_count(comp) as f32);
            }
            let mut scene = e.scene().borrow_mut();
            let Some(cloth) = scene.get_as_mut::<Cloth>(comp) else { return 0 };
            return match m {
                "Reset" => {
                    cloth.commands.reset = true;
                    1
                }
                // The velocity as "x y z"; a non-zero number replaces the particles' velocities with it.
                "AddVelocity" => {
                    let mut v = [0.0f32; 3];
                    if scan_f32(s, &mut v) != 3 || !v.iter().all(|f| f.is_finite()) {
                        return 0;
                    }
                    cloth.add_velocity(Vec3::new(v[0], v[1], v[2]), farg != 0.0);
                    1
                }
                "ApplyPreset" => cloth.apply_preset(s) as i32,
                _ => 0,
            };
        }
        if is_particles {
            if m == "IsPlaying" || m == "ParticleCount" {
                let (playing, gpu_sim, cpu_len) = {
                    let scene = e.scene().borrow();
                    let Some(ps) = scene.get_as::<ParticleSystem>(comp) else { return 0 };
                    (ps.playing, ps.gpu_simulation, ps.particles.len())
                };
                return if m == "IsPlaying" {
                    ret(if playing { 1.0 } else { 0.0 })
                } else if gpu_sim {
                    let n = super::with_renderer(|r| r.gpu_particle_alive_count(comp)).flatten().unwrap_or(0);
                    ret(n as f32)
                } else {
                    ret(cpu_len as f32)
                };
            }
            let mut scene = e.scene().borrow_mut();
            let emitter = EmitterTransform::of(&scene, owner);
            let Some(ps) = scene.get_as_mut::<ParticleSystem>(comp) else { return 0 };
            return match m {
                "Play" => {
                    ps.play(Some(&emitter));
                    1
                }
                "Stop" => {
                    ps.stop(farg != 0.0);
                    1
                }
                "Clear" => {
                    ps.clear();
                    1
                }
                "Emit" => {
                    if !s.is_empty()
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(s)
                    {
                        let vec3 = |key: &str| {
                            let a = v.get(key)?.as_array()?;
                            Some(zengine_math::Vec3::new(
                                a.first()?.as_f64()? as f32,
                                a.get(1)?.as_f64()? as f32,
                                a.get(2)?.as_f64()? as f32,
                            ))
                        };
                        let col = |key: &str| {
                            let a = v.get(key)?.as_array()?;
                            Some(zengine_math::Color::rgba(
                                a.first()?.as_f64()? as f32,
                                a.get(1)?.as_f64()? as f32,
                                a.get(2)?.as_f64()? as f32,
                                a.get(3).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                            ))
                        };
                        let params = zengine_scene::components::ParticleEmitParams {
                            position: vec3("position"),
                            velocity: vec3("velocity"),
                            start_lifetime: v.get("startLifetime").and_then(|x| x.as_f64()).map(|x| x as f32),
                            start_size: v.get("startSize").and_then(|x| x.as_f64()).map(|x| x as f32),
                            start_color: col("startColor"),
                            rotation: v.get("rotation").and_then(|x| x.as_f64()).map(|x| x as f32),
                            angular_velocity: v.get("angularVelocity").and_then(|x| x.as_f64()).map(|x| x as f32),
                            apply_shape_to_position: v
                                .get("applyShapeToPosition")
                                .and_then(|x| x.as_bool())
                                .unwrap_or(false),
                        };
                        ps.emit_with_params(farg as i32, Some(&emitter), &params);
                    } else {
                        ps.emit(farg as i32, Some(&emitter));
                    }
                    1
                }
                _ => 0,
            };
        }
        if !is_animator {
            return 0;
        }
        let layer = |v: i32| usize::try_from(v).ok();
        let mut an = e.animation().borrow_mut();
        let mut db = e.db().borrow_mut();
        let scene = e.scene().borrow();
        match m {
            "Play" => an.play(&mut db, &scene, comp, s, farg, 0) as i32,
            "PlayInLayer" => {
                let Some(bar) = s.rfind('|') else { return 0 };
                let Some(l) = layer(atoi(&s[bar + 1..])) else { return 0 };
                an.play(&mut db, &scene, comp, &s[..bar], farg, l) as i32
            }
            "SetLayerWeight" => {
                layer(atoi(s)).is_some_and(|l| an.set_layer_weight(&mut db, &scene, comp, l, farg)) as i32
            }
            "GetLayerWeight" => match layer(atoi(s)).and_then(|l| an.layer_weight(comp, l)) {
                Some(w) => ret(w),
                None => 0,
            },
            "LayerCount" => ret(an.layer_count(comp) as f32),
            "SetFloat" => an.set_float(&mut db, &scene, comp, s, farg) as i32,
            "SetTrigger" => an.set_trigger(&mut db, &scene, comp, s, true) as i32,
            "ResetTrigger" => an.set_trigger(&mut db, &scene, comp, s, false) as i32,
            "GetFloat" => match an.get_float(&mut db, &scene, comp, s) {
                Some(v) => ret(v),
                None => 0,
            },
            "IsInTransition" => ret(if an.is_in_transition(comp) { 1.0 } else { 0.0 }),
            "GetNormalizedTime" => match an.current_state(comp, 0) {
                Some((_, t)) => ret(t),
                None => 0,
            },
            _ => 0,
        }
    })
}

/// `NativeApi::anim_param`: an Animator parameter without the method name and allocations of [`comp_call`].
unsafe extern "C" fn anim_param(comp: u32, op: i32, name: *const c_char, value: f32, result: *mut f32) -> i32 {
    bridge("anim_param", 0, |e| {
        if name.is_null() {
            return 0;
        }
        // SAFETY: a NUL-terminated name.
        let Ok(name) = unsafe { std::ffi::CStr::from_ptr(name) }.to_str() else { return 0 };
        let scene = e.scene().borrow();
        if !scene.component(comp).is_some_and(|c| c.data.is::<Animator>()) {
            return 0;
        }
        let mut an = e.animation().borrow_mut();
        let mut db = e.db().borrow_mut();
        match op {
            0 => an.set_float(&mut db, &scene, comp, name, value) as i32,
            1 => match an.get_float(&mut db, &scene, comp, name) {
                Some(v) => {
                    // SAFETY: one float.
                    unsafe { write(result, &[v]) };
                    1
                }
                None => 0,
            },
            2 | 3 => an.set_trigger(&mut db, &scene, comp, name, op == 2) as i32,
            _ => 0,
        }
    })
}

/// `NativeApi::blend_shapes`: the blend shapes of a skinned renderer's mesh and their weights (scripts set them every
/// frame, so without strings).
unsafe extern "C" fn blend_shapes(
    comp: u32,
    op: i32,
    index: i32,
    values: *mut f32,
    count: i32,
    name: *mut c_char,
    cap: i32,
) -> i32 {
    bridge("blend_shapes", -1, |e| {
        let mutating = matches!(op, 4 | 7 | 9 | 11);
        if !mutating {
            let scene = e.scene().borrow();
            let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(comp) else { return -1 };
            let Some(mesh) = e.db().borrow_mut().load_mesh(&sm.mesh) else {
                return if matches!(op, 0 | 5) { 0 } else { -1 };
            };
            if op == 5 {
                return mesh.sub_mesh_count() as i32;
            }
            if op >= 6 {
                let Ok(i) = usize::try_from(index) else { return -1 };
                if i >= mesh.sub_mesh_count() {
                    return -1;
                }
                return match op {
                    6 => i32::from(sm.sub_mesh_visible(i)),
                    // SAFETY: the caller provides cap bytes for the result.
                    8 => unsafe { copy_str(sm.sub_mesh_material(i), name, cap) },
                    10 if !values.is_null() && count == 4 => {
                        let c = sm.sub_mesh_tint(i);
                        // SAFETY: four output floats.
                        unsafe { write(values, &[c.r, c.g, c.b, c.a]) };
                        1
                    }
                    _ => -1,
                };
            }
            let shapes = &mesh.blend_shapes;
            let at = usize::try_from(index).ok().filter(|&i| i < shapes.len() || op == 0 || op == 2);
            let n = usize::try_from(count).unwrap_or(0);
            return match (op, at) {
                (0, _) => shapes.len() as i32,
                // SAFETY: `cap` bytes.
                (1, Some(i)) => unsafe { copy_str(&shapes[i].name, name, cap) },
                (2, _) if !name.is_null() => {
                    // SAFETY: a NUL-terminated name.
                    let wanted = unsafe { std::ffi::CStr::from_ptr(name) }.to_bytes();
                    shapes.iter().position(|s| s.name.as_bytes() == wanted).map_or(-1, |i| i as i32)
                }
                (3, Some(i)) => {
                    let n = n.min(shapes.len() - i);
                    if !values.is_null() {
                        for k in 0..n {
                            let w = sm.blend_shape_weights.get(i + k).copied().unwrap_or(0.0);
                            // SAFETY: `count` >= n floats.
                            unsafe { *values.add(k) = w };
                        }
                    }
                    n as i32
                }
                _ => -1,
            };
        }
        let mut scene = e.scene().borrow_mut();
        let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(comp) else { return -1 };
        let Some(mesh) = e.db().borrow_mut().load_mesh(&sm.mesh) else {
            return -1;
        };
        if op >= 6 {
            let Ok(i) = usize::try_from(index) else { return -1 };
            if i >= mesh.sub_mesh_count() {
                return -1;
            }
            return match op {
                7 => {
                    let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                    sm.sub_mesh_mut(i).visible = count != 0;
                    1
                }
                9 if !name.is_null() => {
                    let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                    let dest = if i == 0 { &mut sm.material } else { &mut sm.sub_mesh_mut(i).material };
                    // SAFETY: NUL-terminated input.
                    *dest = unsafe { text(name) };
                    1
                }
                11 if !values.is_null() && count == 4 => {
                    // SAFETY: four input floats.
                    let [r, g, b, a] = unsafe { values.cast::<[f32; 4]>().read() };
                    let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                    sm.sub_mesh_mut(i).tint = Color::rgba(r, g, b, a);
                    1
                }
                _ => -1,
            };
        }
        let shapes = &mesh.blend_shapes;
        let at = usize::try_from(index).ok().filter(|&i| i < shapes.len());
        let n = usize::try_from(count).unwrap_or(0);
        match (op, at) {
            (4, Some(i)) if !values.is_null() => {
                let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                let n = n.min(shapes.len() - i);
                if sm.blend_shape_weights.len() < i + n {
                    sm.blend_shape_weights.resize(i + n, 0.0);
                }
                for k in 0..n {
                    // SAFETY: `count` >= n floats.
                    sm.blend_shape_weights[i + k] = unsafe { *values.add(k) };
                }
                n as i32
            }
            _ => -1,
        }
    })
}

/// `NativeApi::mesh_data`: the geometry of a component read in bulk: the imported mesh of a skinned renderer (for
/// scripts that bind deformers to it) or the particles of a running cloth.
unsafe extern "C" fn mesh_data(comp: u32, what: i32, start: i32, buffer: *mut c_void, count: i32) -> i32 {
    bridge("mesh_data", -1, |e| {
        let scene = e.scene().borrow();
        let Ok(start) = usize::try_from(start) else { return -1 };
        let room = usize::try_from(count).unwrap_or(0);
        // Cloth particles: 5 where they are shown, 6 where the animated pose had them in the same update.
        if let Some(cloth) = scene.get_as::<Cloth>(comp) {
            if !matches!(what, 5 | 6) {
                return -1;
            }
            let system = e.cloth().borrow();
            let Some((posed, drawn)) = system.positions(comp) else { return 0 };
            let n = room.min(posed.len().saturating_sub(start));
            if n == 0 || buffer.is_null() {
                return 0;
            }
            let blend = cloth.blend_weight.clamp(0.0, 1.0);
            // SAFETY: room for `count` >= n positions of 3 floats.
            let out = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<[f32; 3]>(), n) };
            for (o, (&pose, &sim)) in out.iter_mut().zip(posed[start..].iter().zip(&drawn[start..])) {
                let p = if what == 5 { pose.lerp(sim, blend) } else { pose };
                *o = [p.x, p.y, p.z];
            }
            return n as i32;
        }
        let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(comp) else { return -1 };
        let Some(mesh) = e.db().borrow_mut().load_mesh(&sm.mesh) else { return 0 };
        let len = match what {
            0 => return mesh.vertices.len() as i32,
            1 => return mesh.indices.len() as i32,
            2 | 3 => mesh.vertices.len(),
            4 => mesh.indices.len(),
            _ => return -1,
        };
        let n = room.min(len.saturating_sub(start));
        if n == 0 || buffer.is_null() {
            return 0;
        }
        if what == 4 {
            // SAFETY: room for `count` >= n ints.
            unsafe { std::ptr::copy_nonoverlapping(mesh.indices[start..].as_ptr(), buffer.cast::<u32>(), n) };
        } else {
            // SAFETY: room for `count` >= n vertices of 3 floats.
            let out = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<[f32; 3]>(), n) };
            for (o, v) in out.iter_mut().zip(&mesh.vertices[start..]) {
                let p = if what == 2 { v.position } else { v.normal };
                *o = [p.x, p.y, p.z];
            }
        }
        n as i32
    })
}

/// `NativeApi::deformer`: the sparse deformer of a skinned renderer (scripts move its nodes every frame).
unsafe extern "C" fn deformer(
    comp: u32,
    op: i32,
    start: i32,
    count: i32,
    vertices: *const i32,
    nodes: *const i32,
    weights: *const f32,
    positions: *const f32,
    normals: *const f32,
) -> i32 {
    /// `len` values at `p`; empty for a null pointer.
    ///
    /// # Safety
    /// `p` is null or points at `len` values that live as long as the call.
    unsafe fn list<'a, T>(p: *const T, len: usize) -> &'a [T] {
        // SAFETY: the caller's.
        if p.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(p, len) } }
    }
    bridge("deformer", -1, |e| {
        let mut scene = e.scene().borrow_mut();
        let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(comp) else { return -1 };
        if op == 2 {
            if sm.deformer.is_some()
                && let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp)
            {
                sm.deformer = None;
            }
            return 1;
        }
        let Some(mesh) = e.db().borrow_mut().load_mesh(&sm.mesh) else {
            return if op == 0 { -1 } else { 0 };
        };
        let (vertex_count, bound) = (mesh.vertices.len(), sm.deformer_of(mesh.vertices.len()).is_some());
        let n = usize::try_from(count).unwrap_or(0);
        match op {
            0 => {
                // SAFETY: `count` entries of each list.
                let (v, node, w) = unsafe { (list(vertices, n), list(nodes, n), list(weights, n)) };
                let nodes = usize::try_from(start).unwrap_or(0);
                let Some(d) = VertexDeformer::new(&sm.mesh, vertex_count, nodes, v, node, w) else { return -1 };
                let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                sm.deformer = Some(Box::new(d));
                1
            }
            1 => {
                let Ok(start) = usize::try_from(start) else { return -1 };
                if !bound {
                    return 0;
                }
                // SAFETY: 3 floats per node of `count`.
                let (p, q) = unsafe { (list(positions, n * 3), list(normals, n * 3)) };
                let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
                let Some(d) = sm.deformer.as_mut() else { return 0 };
                d.set(start, p, q).map_or(-1, |set| set as i32)
            }
            3 => sm.deformer_of(vertex_count).map_or(0, |d| d.node_count() as i32),
            _ => -1,
        }
    })
}

/// String-valued component queries ("CurrentState", "CurrentStateInLayer:<n>"); the length, -1 when unknown.
unsafe extern "C" fn comp_query_string(comp: u32, method: *const c_char, buf: *mut c_char, cap: i32) -> i32 {
    bridge("comp_query_string", -1, |e| {
        if method.is_null() {
            return -1;
        }
        // SAFETY: NUL-terminated method.
        let m = unsafe { cstr_cow(method) };
        let m = m.as_ref();
        let is_animator = {
            let scene = e.scene().borrow();
            let Some(c) = scene.component(comp) else { return -1 };
            c.data.is::<Animator>()
        };
        if !is_animator {
            return -1;
        }
        let an = e.animation().borrow();
        if let Some(rest) = m.strip_prefix("CurrentStateInLayer:") {
            let state = usize::try_from(atoi(rest)).ok().and_then(|l| an.current_state(comp, l));
            // SAFETY: `cap` bytes.
            return unsafe { copy_str(state.as_ref().map_or("", |(n, _)| n.as_str()), buf, cap) };
        }
        if m == "CurrentState" {
            return match an.current_state(comp, 0) {
                // SAFETY: `cap` bytes.
                Some((name, _)) => unsafe { copy_str(&name, buf, cap) },
                None => -1,
            };
        }
        -1
    })
}

unsafe extern "C" fn ui_pointer_over() -> i32 {
    bridge("ui_pointer_over", 0, |e| e.ui().borrow().pointer_over_ui() as i32)
}

unsafe extern "C" fn ui_op(op: i32, go: u32, aux: u32, p: *const f32, out: *mut f32) -> i32 {
    bridge("ui_op", 0, |e| match op {
        0 => e.ui().borrow().selected() as i32,
        1 => {
            e.ui().borrow_mut().set_selected(go);
            1
        }
        2 => {
            let (w, h) = (e.screen_width.get().max(1), e.screen_height.get().max(1));
            let Some(rect) = e.ui().borrow_mut().rect_of(&e.scene().borrow(), &e.db().borrow(), go, w, h) else {
                return 0;
            };
            // SAFETY: caller provides 4 floats or null.
            unsafe { write(out, &rect) };
            1
        }
        3 => {
            if p.is_null() {
                return 0;
            }
            // SAFETY: caller provides 2 floats.
            let s = unsafe { std::slice::from_raw_parts(p, 2) };
            let (w, h) = (e.screen_width.get().max(1), e.screen_height.get().max(1));
            let Some(pt) = e.ui().borrow_mut().screen_to_local_point(
                &e.scene().borrow(),
                &e.db().borrow(),
                go,
                zengine_math::Vec2::new(s[0], s[1]),
                aux,
                w,
                h,
            ) else {
                return 0;
            };
            // SAFETY: caller provides 2 floats or null.
            unsafe { write(out, &[pt.x, pt.y]) };
            1
        }
        4 => {
            if p.is_null() {
                return 0;
            }
            // SAFETY: caller provides 2 floats.
            let s = unsafe { std::slice::from_raw_parts(p, 2) };
            e.ui().borrow().set_scroll_normalized(&mut e.scene().borrow_mut(), go, zengine_math::Vec2::new(s[0], s[1]));
            1
        }
        _ => 0,
    })
}

pub(super) fn fill(a: &mut NativeApi) {
    a.audio_play = Some(audio_play);
    a.audio_stop = Some(audio_stop);
    a.audio_is_playing = Some(audio_is_playing);
    a.audio_mixer = Some(audio_mixer);
    a.audio_source_op = Some(audio_source_op);
    a.comp_call = Some(comp_call);
    a.anim_param = Some(anim_param);
    a.blend_shapes = Some(blend_shapes);
    a.mesh_data = Some(mesh_data);
    a.deformer = Some(deformer);
    a.comp_query_string = Some(comp_query_string);
    a.ui_pointer_over = Some(ui_pointer_over);
    a.ui_op = Some(ui_op);
}
