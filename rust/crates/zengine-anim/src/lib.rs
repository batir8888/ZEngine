//! Animation (port of Animation.h / Model.h): curves and clips, animator controllers, the animation runtime, and
//! glTF / FBX model import with its sub-assets.

mod animated;
mod assets;
mod clip;
mod controller;
mod fbx;
mod model;
mod system;

pub use animated::{
    AnimatableProperty, animation_path_of, collect_animatable, read_animated, resolve_animation_path, write_animated,
};
pub use assets::{
    AnimAssets, ZModelLoader, create_controller_asset, install, load_clip, load_controller, load_model,
    register_zmodel_loader, save_clip, save_controller,
};
pub use clip::{AnimationBinding, AnimationClip, AnimationCurve, AnimationEvent, KeyMode, Keyframe};
pub use controller::{
    AnimCondition, AnimLayer, AnimParam, AnimState, AnimTransition, AnimatorController, BlendChild, BlendTree,
    BlendType, CondMode, LayerBlending, MotionType, ParamType, blend_weights,
};
pub use fbx::load_fbx;
pub use model::*;
pub use system::{AnimationSystem, FiredEvent, PlayableLayer, PlayableSample, apply_layers, sample};
