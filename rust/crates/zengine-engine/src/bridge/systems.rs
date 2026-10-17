//! Audio sources, generic component methods (particle systems, animators) and the UI pointer state.

use std::ffi::c_char;

use zengine_scene::components::{Animator, EmitterTransform, ParticleSystem};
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
    a.comp_query_string = Some(comp_query_string);
    a.ui_pointer_over = Some(ui_pointer_over);
}
