//! Small, deterministic reference library. All presets use the same public
//! brush description as project assets and can be exported as ordinary JSON.
use crate::{ModelError, Result};
use serde_json::{Value, json};

pub(super) const NAMES: [&str; 12] = [
    "hard_round",
    "soft_round",
    "flat",
    "pencil",
    "dry_bristle",
    "airbrush",
    "pores",
    "stitch",
    "scratch",
    "paint_chip",
    "splatter",
    "rivet",
];

fn tip(name: &str) -> Value {
    if name == "pores" {
        return json!("pores");
    }
    if name == "rivet" {
        return json!("ring");
    }
    if !matches!(name, "flat" | "pencil" | "dry_bristle" | "stitch" | "scratch" | "paint_chip" | "splatter") {
        return json!("solid");
    }
    let mut mask = [[0u8; 48]; 48];
    for (j, row) in mask.iter_mut().enumerate() {
        for (i, p) in row.iter_mut().enumerate() {
            let (x, y) = ((i as f32 + 0.5) / 24. - 1., 1. - (j as f32 + 0.5) / 24.);
            let r = x.hypot(y);
            let mut h = ((i * 127 + j * 997) as u32).wrapping_mul(0x9e3779b9);
            h ^= h >> 13;
            let grain = (h & 255) as f32 / 255.;
            let stripe = (j as u32).wrapping_mul(0x51ed270b) >> 24;
            let strength = match name {
                "flat" => ((0.42 - x.abs()) * 25.).clamp(0., 1.),
                "pencil" => (1. - r) * (0.35 + 0.65 * grain),
                "dry_bristle" => {
                    if stripe % 5 < 2 {
                        0.
                    } else {
                        (0.55 + grain * 0.45) * (1. - x.abs())
                    }
                }
                "stitch" => {
                    let edge = (x.abs() - 0.57).max(0.).hypot(y);
                    ((0.25 - edge) * 12.).clamp(0., 1.) * (0.78 + 0.22 * (x * 47. - y * 6.).cos())
                }
                "scratch" => ((1. - x.abs()) * 0.14 - (y + 0.025 * (x * 8.).sin()).abs()).max(0.) * 14.,
                "paint_chip" => {
                    let a = y.atan2(x);
                    let edge = 0.63
                        + 0.1 * (a * 5.).cos()
                        + 0.12 * (a * 7. + 0.8).sin()
                        + 0.06 * (a * 19.).cos()
                        + 0.09 * grain;
                    ((edge - r) * 22.).clamp(0., 1.)
                }
                "splatter" => [
                    (-0.25f32, 0.12f32, 0.21f32),
                    (0.51, 0.35, 0.12),
                    (0.2, -0.41, 0.15),
                    (-0.49, -0.27, 0.09),
                    (-0.11, 0.68, 0.085),
                    (0.64, -0.08, 0.06),
                    (0.07, 0.32, 0.055),
                    (-0.55, 0.59, 0.05),
                ]
                .iter()
                .map(|&(cx, cy, rad)| ((rad - (x - cx).hypot(y - cy)) * 28.).clamp(0., 1.))
                .fold(0., f32::max),
                _ => 0.,
            };
            *p = (strength * 255.).round() as u8;
        }
    }
    json!(mask.iter().map(|row| &row[..]).collect::<Vec<_>>())
}

pub(super) fn preset(name: &str) -> Result<Value> {
    let (label, tag, hardness, mut settings) = match name {
        "hard_round" => ("Hard round", "basic", 1., json!({"mode":"continuous"})),
        "soft_round" => ("Soft round", "basic", 0., json!({"mode":"continuous"})),
        "flat" => ("Flat", "basic", 1., json!({"mode":"continuous","angle_deg":-27})),
        "pencil" => (
            "Pencil",
            "drawing",
            0.9,
            json!({"mode":"repeat","step_diameter":0.08,"flow":0.8,"scatter":0.06,"aspect":0.35}),
        ),
        "dry_bristle" => {
            ("Dry bristle", "drawing", 0.94, json!({"mode":"repeat","step_diameter":0.12,"orientation":"tangent"}))
        }
        "airbrush" => (
            "Airbrush",
            "drawing",
            0.,
            json!({"mode":"spray","flow":0.17,"accumulate":true,"scatter":0.9,"step_diameter":0.04}),
        ),
        "pores" => ("Pores", "surface", 0.8, json!({"mode":"repeat","step_diameter":0.73,"scatter":0.12})),
        "stitch" => ("Stitch", "fabric", 1., json!({"mode":"repeat","step_diameter":1.02,"orientation":"tangent"})),
        "scratch" => ("Scratch", "wear", 1., json!({"mode":"repeat","step_diameter":0.61,"orientation":"tangent"})),
        "paint_chip" => ("Paint chip", "wear", 1., json!({"mode":"repeat","step_diameter":0.78,"scatter":0.48})),
        "splatter" => ("Splatter", "drawing", 1., json!({"mode":"spray","step_diameter":0.34,"scatter":0.86})),
        "rivet" => ("Rivet", "hardware", 1., json!({"mode":"repeat","step_diameter":1.27})),
        _ => return Err(ModelError::not_found(format!("unknown builtin brush '{name}'"))),
    };
    settings["seed"] = json!(1701);
    let channels = match name {
        "stitch" => json!({"albedo":[244,186,101],"roughness":0.78,"height":0.75}),
        "pores" => json!({"albedo":[217,142,107],"height":0.37}),
        "scratch" => json!({"albedo":[205,222,230],"roughness":0.42,"height":0.3}),
        "paint_chip" => json!({"albedo":[219,116,75],"roughness":0.87}),
        "rivet" => json!({"albedo":[195,207,222],"metallic":0.92,"height":0.79}),
        "pencil" => json!({"albedo":[229,205,158]}),
        "dry_bristle" => json!({"albedo":[249,151,94]}),
        "airbrush" => json!({"albedo":[157,179,255]}),
        "splatter" => json!({"albedo":[241,173,84]}),
        _ => json!({"albedo":[87,216,190]}),
    };
    Ok(
        json!({"name":label,"version":1,"tags":[tag],"tip":tip(name),"hardness":hardness,"stroke":settings,"channels":channels}),
    )
}
