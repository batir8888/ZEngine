//! Audio sources, generic component methods (particle systems, animators) and the UI pointer state.

use std::ffi::c_char;

use zengine_scene::components::{Animator, EmitterTransform, ParticleSystem, SkinnedMeshRenderer};
use zengine_script::NativeApi;

use super::{atoi, bridge, copy_str, text, write};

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
        let (m, s) = unsafe { (text(method), text(sarg)) };
        let ret = |v: f32| {
            // SAFETY: one float.
            unsafe { write(result, &[v]) };
            1
        };
        let (is_particles, is_animator, owner) = {
            let scene = e.scene().borrow();
            let Some(c) = scene.component(comp) else { return 0 };
            (c.data.is::<ParticleSystem>(), c.data.is::<Animator>(), c.owner)
        };
        if is_particles {
            let mut scene = e.scene().borrow_mut();
            let emitter = EmitterTransform::of(&scene, owner);
            let Some(ps) = scene.get_as_mut::<ParticleSystem>(comp) else { return 0 };
            return match m.as_str() {
                "Play" => {
                    ps.play(Some(&emitter));
                    1
                }
                "Stop" => {
                    ps.stop(farg != 0.0);
                    1
                }
                "Clear" => {
                    ps.particles.clear();
                    1
                }
                "Emit" => {
                    ps.emit(farg as i32, Some(&emitter));
                    1
                }
                "IsPlaying" => ret(if ps.playing { 1.0 } else { 0.0 }),
                "ParticleCount" => ret(ps.particles.len() as f32),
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
        match m.as_str() {
            "Play" => an.play(&mut db, &scene, comp, &s, farg, 0) as i32,
            "PlayInLayer" => {
                let Some(bar) = s.rfind('|') else { return 0 };
                let Some(l) = layer(atoi(&s[bar + 1..])) else { return 0 };
                an.play(&mut db, &scene, comp, &s[..bar], farg, l) as i32
            }
            "SetLayerWeight" => {
                layer(atoi(&s)).is_some_and(|l| an.set_layer_weight(&mut db, &scene, comp, l, farg)) as i32
            }
            "GetLayerWeight" => match layer(atoi(&s)).and_then(|l| an.layer_weight(comp, l)) {
                Some(w) => ret(w),
                None => 0,
            },
            "LayerCount" => ret(an.layer_count(comp) as f32),
            "SetFloat" => an.set_float(&mut db, &scene, comp, &s, farg) as i32,
            "SetTrigger" => an.set_trigger(&mut db, &scene, comp, &s, true) as i32,
            "ResetTrigger" => an.set_trigger(&mut db, &scene, comp, &s, false) as i32,
            "GetFloat" => match an.get_float(&mut db, &scene, comp, &s) {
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
        let mut scene = e.scene().borrow_mut();
        let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(comp) else { return -1 };
        let Some(mesh) = e.db().borrow_mut().load_mesh(&sm.mesh) else { return if op == 0 { 0 } else { -1 } };
        let shapes = &mesh.blend_shapes;
        let at = usize::try_from(index).ok().filter(|&i| i < shapes.len() || op == 0 || op == 2);
        let n = usize::try_from(count).unwrap_or(0);
        match (op, at) {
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
                let w: Vec<f32> = (i..i + n).map(|k| sm.blend_shape_weights.get(k).copied().unwrap_or(0.0)).collect();
                // SAFETY: `count` >= n floats.
                unsafe { write(values, &w) };
                n as i32
            }
            (4, Some(i)) if !values.is_null() => {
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

/// String-valued component queries ("CurrentState", "CurrentStateInLayer:<n>"); the length, -1 when unknown.
unsafe extern "C" fn comp_query_string(comp: u32, method: *const c_char, buf: *mut c_char, cap: i32) -> i32 {
    bridge("comp_query_string", -1, |e| {
        if method.is_null() {
            return -1;
        }
        // SAFETY: NUL-terminated method.
        let m = unsafe { text(method) };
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

pub(super) fn fill(a: &mut NativeApi) {
    a.audio_play = Some(audio_play);
    a.audio_stop = Some(audio_stop);
    a.audio_is_playing = Some(audio_is_playing);
    a.comp_call = Some(comp_call);
    a.anim_param = Some(anim_param);
    a.blend_shapes = Some(blend_shapes);
    a.comp_query_string = Some(comp_query_string);
    a.ui_pointer_over = Some(ui_pointer_over);
}
