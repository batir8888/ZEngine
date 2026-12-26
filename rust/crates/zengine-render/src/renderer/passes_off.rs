//! Passes turned off for profiling (the player's `--render-off`): what a pass costs, measured as the frame time with
//! and without it, where the GPU has no timers between commands (browsers). Every view of the process loses them.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{Antialiasing, ViewParams};

/// The names `--render-off` takes, a bit each.
pub const PASS_NAMES: [&str; 17] = [
    "post",
    "bloom",
    "ssr",
    "ssao",
    "ssrtgi",
    "dof",
    "motion-blur",
    "auto-exposure",
    "fxaa",
    "shadows",
    "occlusion",
    "particles",
    "fog",
    "gi",
    "local-lights",
    "smaa",
    "taa",
];

static OFF: AtomicU32 = AtomicU32::new(0);

/// Passes web builds never draw: screen-space GI (SSRTGI) costs a browser on an integrated GPU more than it gives
/// (Norilsk, Intel UHD: 2.4-4 ms of a 15.6 ms frame); their indirect light comes from baked lighting or the radiance
/// cascades.
const ALWAYS_OFF: u32 = if cfg!(target_os = "emscripten") { 1 << 4 } else { 0 };

fn bit(name: &str) -> u32 {
    1 << PASS_NAMES.iter().position(|n| *n == name).expect("a pass name")
}

fn off() -> u32 {
    // Occlusion culling is compute work: off in the renderer's mode without compute.
    let no_compute = if crate::program::no_compute() { 1 << 10 } else { 0 };
    OFF.load(Ordering::Relaxed) | ALWAYS_OFF | no_compute
}

/// Turns off the passes of a comma-separated list of [`PASS_NAMES`] (empty: none); an unknown name is an error and
/// changes nothing.
pub fn set_passes_off(list: &str) -> Result<(), String> {
    let mut off = 0;
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match PASS_NAMES.iter().position(|n| *n == name) {
            Some(i) => off |= 1 << i,
            None => return Err(format!("unknown pass '{name}' (passes: {})", PASS_NAMES.join(", "))),
        }
    }
    OFF.store(off, Ordering::Relaxed);
    Ok(())
}

/// Whether the pass `name` (one of [`PASS_NAMES`]) is turned off.
pub(super) fn is_off(name: &str) -> bool {
    off() & bit(name) != 0
}

/// `vp` without the passes turned off, or `None` when none are.
pub(super) fn view<'a>(vp: &ViewParams<'a>) -> Option<ViewParams<'a>> {
    if off() == 0 {
        return None;
    }
    let mut v = vp.clone();
    let p = &mut v.post;
    for (name, flag) in [
        ("post", &mut p.enabled),
        ("bloom", &mut p.bloom),
        ("ssr", &mut p.ssr),
        ("ssao", &mut p.ssao),
        ("ssrtgi", &mut p.ssrtgi),
        ("dof", &mut p.dof),
        ("motion-blur", &mut p.motion_blur),
        ("auto-exposure", &mut p.auto_exposure),
    ] {
        *flag &= !is_off(name);
    }
    for (name, flag) in [
        ("shadows", &mut v.shadows),
        ("occlusion", &mut v.occlusion_culling),
        ("particles", &mut v.particles),
        ("fog", &mut v.fog),
        ("gi", &mut v.auto_lighting),
    ] {
        *flag &= !is_off(name);
    }
    let mode = match v.antialiasing {
        Antialiasing::Off => None,
        Antialiasing::Fxaa => Some("fxaa"),
        Antialiasing::Smaa | Antialiasing::Msaa4 => Some("smaa"),
        Antialiasing::Taa { .. } | Antialiasing::FastTaa { .. } => Some("taa"),
    };
    if mode.is_some_and(is_off) {
        v.antialiasing = Antialiasing::Off;
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_builds_never_draw_ssrtgi() {
        assert_eq!(PASS_NAMES[4], "ssrtgi");
        assert_eq!(ALWAYS_OFF, if cfg!(target_os = "emscripten") { bit("ssrtgi") } else { 0 });
        // What `off` turns off without compute.
        assert_eq!(1 << 10, bit("occlusion"));
    }

    #[test]
    fn names_turn_passes_off() {
        assert!(set_passes_off("bloom, shadows,nope").is_err());
        set_passes_off("bloom, shadows").unwrap();
        assert!(is_off("bloom") && is_off("shadows") && !is_off("post"));
        set_passes_off("").unwrap();
        assert!(!is_off("bloom"));
    }
}
