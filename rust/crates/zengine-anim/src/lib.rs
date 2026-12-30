//! Animation (port of Animation.h / Model.h): curves and clips, animator controllers, the animation runtime, and
//! glTF / FBX model import with its sub-assets.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod animated;
mod assets;
pub mod cache;
pub mod character;
mod clip;
mod controller;
pub mod dynamics;
mod model;
mod system;

pub use animated::{
    AnimatableAssetProperty, AnimatableProperty, animation_path_of, collect_animatable, collect_animatable_assets,
    read_animated, read_animated_asset, resolve_animation_path, write_animated, write_animated_asset,
};
pub use assets::{
    AnimAssets, FbxExternalImages, FbxLoader, ZModelLoader, create_controller_asset, import_models, install, load_clip,
    load_controller, load_fbx, load_model, register_fbx_loader, register_zmodel_loader, save_clip, save_controller,
};
pub use cache::{
    MODEL_CACHE_FILE, compress_model_cache, model_cache_current, model_settings_hash, model_source_stamp,
    read_model_cache, write_model_cache,
};
pub use clip::{
    AnimationBinding, AnimationClip, AnimationCurve, AnimationEvent, KeyMode, Keyframe, ObjectBinding, ObjectCurve,
    ObjectKeyframe,
};
pub use controller::{
    AnimCondition, AnimLayer, AnimParam, AnimState, AnimTransition, AnimatorController, BlendChild, BlendTree,
    BlendType, CondMode, LayerBlending, MotionType, ParamType, blend_weights,
};
pub use model::*;
pub use system::{AnimationSystem, FiredEvent, PlayableLayer, PlayableSample, apply_layers, sample};
