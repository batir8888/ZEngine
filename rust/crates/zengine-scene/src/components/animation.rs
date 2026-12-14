//! The Animator component (C++ Animation.h). Clips, controllers and the runtime live in zengine-anim.

use crate::{Archive, Component, p_asset, p_range};

/// Plays an animator controller (or a single clip) on the hierarchy below its object.
#[derive(Clone, Debug)]
pub struct Animator {
    /// AnimatorController asset reference.
    pub controller: String,
    /// Optional: plays a single clip when there is no controller.
    pub clip: String,
    /// Model asset with optional pose, IK, twist and corrective controls.
    pub character: String,
    pub speed: f32,
}

impl Default for Animator {
    fn default() -> Self {
        Self { controller: String::new(), clip: String::new(), character: String::new(), speed: 1.0 }
    }
}

impl Component for Animator {
    fn type_name(&self) -> &'static str {
        "Animator"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.asset_ref(&p_asset("controller", "AnimatorController"), &mut self.controller);
        ar.asset_ref(&p_asset("clip", "AnimationClip"), &mut self.clip);
        ar.asset_ref(&p_asset("character", "Model"), &mut self.character);
        ar.float(&p_range("speed", 0.0, 4.0), &mut self.speed);
    }
}
