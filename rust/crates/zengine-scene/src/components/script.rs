use zengine_core::Json;

use crate::{Archive, Component, p};

/// Attaches a managed (C#) behaviour to a GameObject.
#[derive(Debug)]
pub struct ScriptComponent {
    /// Fully-qualified managed type name.
    pub script_type: String,
    /// Serialized public fields.
    pub fields: Json,

    // Runtime (not serialized).
    pub managed_handle: isize,
    /// Managed instance exists.
    pub created: bool,
    /// Awake called.
    pub awoken: bool,
    /// Start called.
    pub started: bool,
    /// OnEnable called.
    pub enabled_called: bool,
    pub failed: bool,
    /// ScriptMessage bits the class implements (LateUpdate/FixedUpdate are skipped otherwise).
    pub message_mask: i32,
}

impl Default for ScriptComponent {
    fn default() -> Self {
        Self {
            script_type: String::new(),
            fields: Json::Object(Default::default()),
            managed_handle: 0,
            created: false,
            awoken: false,
            started: false,
            enabled_called: false,
            failed: false,
            message_mask: !0,
        }
    }
}

impl Component for ScriptComponent {
    fn type_name(&self) -> &'static str {
        "Script"
    }
    fn family(&self) -> Option<&'static str> {
        Some("Script")
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(ScriptComponent {
            script_type: self.script_type.clone(),
            fields: if self.fields.is_object() { self.fields.clone() } else { Json::Object(Default::default()) },
            ..Default::default()
        }))
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.text(&p("scriptType").hidden(), &mut self.script_type);
        ar.raw(&p("fields").hidden(), &mut self.fields);
        if ar.reading() && !self.fields.is_object() {
            self.fields = Json::Object(Default::default());
        }
    }
}
