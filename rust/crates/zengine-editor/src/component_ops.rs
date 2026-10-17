//! Component and object operations of the Inspector and Hierarchy (C++ `ComponentOps.cpp`, FR-SCN-02/03): reset,
//! copy/paste, dependencies (`[RequireComponent]`), static flags.

use zengine_core::{Json, ObjectId};
use zengine_math::{Quat, Vec3};
use zengine_scene::components::ScriptComponent;
use zengine_scene::{ComponentRegistry, JsonReader, JsonWriter, Scene, static_flags};

use crate::app::EditorApp;
use crate::imtk::ui;
use crate::menu;

/// A component's properties as JSON.
pub fn component_props(scene: &mut Scene, c: ObjectId) -> Json {
    let mut m = serde_json::Map::new();
    if let Some(e) = scene.component_mut(c) {
        let mut w = JsonWriter::new(&mut m);
        e.data.describe(&mut w);
    }
    Json::Object(m)
}

/// Writes properties into a component.
pub fn set_component_props(scene: &mut Scene, c: ObjectId, j: &Json) {
    if let Some(e) = scene.component_mut(c) {
        let mut r = JsonReader::new(j);
        e.data.describe(&mut r);
    }
}

/// The key of a component for copy/paste and multiplicity: "Script:`<class>`" or the type name.
pub fn component_key(scene: &Scene, c: ObjectId) -> String {
    let Some(e) = scene.component(c) else { return String::new() };
    if let Some(s) = e.data.downcast_ref::<ScriptComponent>() {
        return format!("Script:{}", s.script_type);
    }
    e.data.type_name().to_string()
}

/// Components an object can have only once.
pub fn single_instance_component(ty: &str) -> bool {
    const SINGLE: [&str; 17] = [
        "Transform",
        "Camera",
        "Light",
        "Rigidbody",
        "CharacterController",
        "MeshRenderer",
        "SkinnedMeshRenderer",
        "SpriteRenderer",
        "Animator",
        "AudioListener",
        "Canvas",
        "RectTransform",
        "Terrain",
        "ParticleSystem",
        "PostProcess",
        "Rigidbody2D",
        "CompositeCollider2D",
    ];
    SINGLE.contains(&ty)
}

impl EditorApp {
    /// Display name of a component that needs `c` (it cannot be removed), empty when none.
    pub fn component_dependent(&self, go: ObjectId, c: ObjectId) -> String {
        let scene = self.scene();
        let Some(entry) = scene.component(c) else { return String::new() };
        let key = match entry.data.downcast_ref::<ScriptComponent>() {
            Some(s) => s.script_type.clone(),
            None => entry.data.type_name().to_string(),
        };
        let Some(obj) = scene.get(go) else { return String::new() };
        // Another component of the same kind satisfies the requirement too.
        let own = component_key(&scene, c);
        if obj.components().iter().filter(|&&o| component_key(&scene, o) == own).count() > 1 {
            return String::new();
        }
        let scripts = self.engine.scripts();
        for &o in obj.components() {
            if o == c {
                continue;
            }
            let Some(oe) = scene.component(o) else { continue };
            if let Some(s) = oe.data.downcast_ref::<ScriptComponent>()
                && scripts.required_components(&s.script_type).contains(&key)
            {
                return format!("{} (Script)", s.script_type);
            }
            let t = oe.data.type_name();
            let ui = matches!(t, "UIImage" | "UIText" | "UIButton" | "UIToggle" | "UISlider");
            if ui && key == "RectTransform" {
                return t.to_string();
            }
        }
        String::new()
    }

    /// Back to the type's defaults (scripts: every field back to the class's initializer).
    pub fn reset_component(&mut self, c: ObjectId) {
        let mut scene = self.scene_mut();
        let Some(e) = scene.component_mut(c) else { return };
        if let Some(s) = e.data.downcast_mut::<ScriptComponent>() {
            s.fields = Json::Object(Default::default());
            return;
        }
        let ty = e.data.type_name();
        let Some(mut fresh) = ComponentRegistry::create(ty) else { return };
        let mut m = serde_json::Map::new();
        fresh.describe(&mut JsonWriter::new(&mut m));
        set_component_props(&mut scene, c, &Json::Object(m));
    }

    /// Resets a Transform (position, rotation, scale).
    pub fn reset_transform(&mut self, go: ObjectId) {
        let mut scene = self.scene_mut();
        let mut t = scene.transform_mut(go);
        t.local_position = Vec3::default();
        t.local_rotation = Quat::default();
        t.local_scale = Vec3::new(1.0, 1.0, 1.0);
    }

    pub fn copy_component(&mut self, c: ObjectId) {
        let (key, props) = {
            let mut scene = self.scene_mut();
            (component_key(&scene, c), component_props(&mut scene, c))
        };
        crate::gui::set_clipboard_text(&crate::json_dump(&props, 2));
        self.set_status(&format!("Copied {key}"), 0);
        self.component_clipboard_type = key;
        self.component_clipboard = props;
    }

    pub fn paste_component_values(&mut self, c: ObjectId) {
        let mut scene = self.scene_mut();
        if self.component_clipboard_type != component_key(&scene, c) {
            return;
        }
        set_component_props(&mut scene, c, &self.component_clipboard);
    }

    pub fn paste_component_as_new(&mut self, go: ObjectId) {
        let ty = self.component_clipboard_type.clone();
        if ty.is_empty() {
            return;
        }
        let c = if let Some(script) = ty.strip_prefix("Script:") {
            self.add_script_with_requirements(go, script)
        } else {
            if single_instance_component(&ty) && self.scene().find_component_by_name(go, &ty).is_some() {
                let name = self.scene().get(go).map(|g| g.name.clone()).unwrap_or_default();
                self.set_status(&format!("'{name}' already has a {ty}"), 0);
                return;
            }
            self.scene_mut().add_component(go, &ty)
        };
        if let Some(c) = c {
            let props = self.component_clipboard.clone();
            set_component_props(&mut self.scene_mut(), c, &props);
        }
    }

    /// Adds a script; the components and scripts its `[RequireComponent]` attributes name are added first.
    pub fn add_script_with_requirements(&mut self, go: ObjectId, ty: &str) -> Option<ObjectId> {
        let reqs = self.engine.scripts().required_components(ty);
        for req in reqs {
            if ComponentRegistry::has(&req) {
                let has = self.scene().find_component_by_name(go, &req).is_some();
                if !has {
                    self.scene_mut().add_component(go, &req);
                }
            } else if self.engine.scripts().has_type(&req) {
                let has = {
                    let scene = self.scene();
                    scene.get(go).is_some_and(|g| {
                        g.components().iter().any(|&c| {
                            scene
                                .component(c)
                                .and_then(|e| e.data.downcast_ref::<ScriptComponent>())
                                .is_some_and(|s| s.script_type == req)
                        })
                    })
                };
                if !has && req != ty {
                    self.add_script_with_requirements(go, &req);
                }
            }
        }
        let mut scene = self.scene_mut();
        let c = scene.add_component(go, "Script")?;
        if let Some(s) = scene.get_as_mut::<ScriptComponent>(c) {
            s.script_type = ty.to_string();
        }
        Some(c)
    }

    /// The Static checkbox of the Inspector header (right-click: individual flags). An immediate-mode item.
    pub fn draw_static_flags(&mut self, go: ObjectId) {
        let flags = self.scene().get(go).map_or(0, |g| g.static_flags);
        let mut all = flags == static_flags::ALL;
        if ui::checkbox_right("Static", &mut all) {
            if let Some(g) = self.scene_mut().get_mut(go) {
                g.static_flags = if all { static_flags::ALL } else { 0 };
            }
            self.mark_changed("Static Flags");
        }
        if ui::is_item_clicked(1) {
            menu::open_popup("##staticflags");
        }
        if ui::is_item_hovered() {
            ui::set_tooltip("Static editor flags (right-click for individual flags)");
        }
        if menu::begin_popup("##staticflags") {
            let list = [
                (static_flags::CONTRIBUTE_GI, "Contribute GI"),
                (static_flags::OCCLUDER, "Occluder Static"),
                (static_flags::BATCHING, "Batching Static"),
                (static_flags::NAVIGATION, "Navigation Static"),
                (static_flags::OCCLUDEE, "Occludee Static"),
                (static_flags::REFLECTION_PROBE, "Reflection Probe Static"),
            ];
            for (bit, name) in list {
                let mut on = flags & bit != 0;
                if menu::checkbox(name, &mut on) {
                    if let Some(g) = self.scene_mut().get_mut(go) {
                        g.static_flags = if on { g.static_flags | bit } else { g.static_flags & !bit };
                    }
                    self.mark_changed("Static Flags");
                }
            }
            menu::end_popup();
        }
    }
}
