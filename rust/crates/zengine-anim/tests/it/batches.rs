use std::sync::Arc;

use zengine_anim::{AnimationClip, KeyMode, Keyframe, sample};
use zengine_scene::Scene;

#[test]
fn exact_step_key_does_not_depend_on_the_previous_cursor() {
    let mut scene = Scene::new();
    let root = scene.create("rig", None);
    let mut clip = AnimationClip { length: 1.0, looping: false, ..Default::default() };
    let curve = &mut clip.get_or_add("", "Transform", "localPosition.x").curve;
    for (time, value) in [(0.0, 1.0), (0.5, 3.0), (1.0, -5.0)] {
        curve.keys.push(Keyframe::new(time, value, KeyMode::Constant));
    }
    let clip = Arc::new(clip);
    for time in [0.0, 0.25, 0.5, 0.9, 0.5, 0.125, 0.5, 1.0] {
        sample(&mut scene, root, &clip, time);
        assert_eq!(scene.transform(root).local_position.x, clip.bindings[0].curve.evaluate(time));
    }
}
