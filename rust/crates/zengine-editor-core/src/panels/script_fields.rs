//! Script fields context and forwarding hook (implementation in `zengine-editor-scripting`).

use std::cell::RefCell;
use std::rc::Rc;

use zengine_assets::AssetDatabase;
use zengine_core::Json;
use zengine_scene::Scene;
use zengine_script::{ScriptFieldInfo, ScriptableClass};

use crate::app::EditorApp;

pub struct ValueCtx<'a> {
    pub scene: &'a Scene,
    pub db: &'a AssetDatabase,
    pub scriptable_assets: Rc<[(String, String)]>,
    pub scriptable_classes: Rc<[ScriptableClass]>,
    pub in_asset: bool,
    pub state: &'a Json,
    pub playing: bool,
    pub scope: &'a str,
    pub invoke: RefCell<Vec<String>>,
}

impl EditorApp {
    pub fn draw_script_members(
        &self,
        fields: &[ScriptFieldInfo],
        extras: &[Json],
        values: &Json,
        ctx: &ValueCtx<'_>,
    ) -> Vec<(String, Json)> {
        (self.extensions.scripting.draw_script_members)(fields, extras, values, ctx)
    }
}

/// The current value of every field: `live` values while playing, else the stored ones, else the defaults.
pub fn current_values(fields: &[ScriptFieldInfo], stored: &Json, live: Option<&Json>) -> Json {
    let mut m = serde_json::Map::new();
    for f in fields {
        let v = live
            .and_then(|l| l.get(&f.name))
            .or_else(|| stored.get(&f.name))
            .cloned()
            .unwrap_or_else(|| f.value.clone());
        m.insert(f.name.clone(), v);
    }
    Json::Object(m)
}
