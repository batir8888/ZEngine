use std::any::Any;
use std::sync::{LazyLock, RwLock};

use zengine_core::ObjectId;

use crate::Archive;
use crate::storage::ComponentStorage;

/// A component attached to a GameObject (the Transform is not one: it lives inside the object).
///
/// Components are plain data plus a property description; systems (rendering, physics, scripts) read and
/// write them through the [`crate::Scene`], which keeps each type in its own dense array.
pub trait Component: Any + Send + ComponentStorage {
    /// The serialized type name ("MeshRenderer", "Script", ...).
    fn type_name(&self) -> &'static str;
    /// Describe serialized properties (used for save/load, Inspector, cloning).
    fn describe(&mut self, _ar: &mut dyn Archive) {}
    fn can_disable(&self) -> bool {
        true
    }
    /// The C++ base class this component derives from ("Collider", "Joint", ...), for family queries.
    fn family(&self) -> Option<&'static str> {
        None
    }
    /// Called after a hierarchy was created from a document; translate stored object ids with `map`.
    fn remap_object_refs(&mut self, _map: &dyn Fn(ObjectId) -> ObjectId) {}
}

impl dyn Component {
    pub fn downcast_ref<T: Component>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref()
    }
    pub fn downcast_mut<T: Component>(&mut self) -> Option<&mut T> {
        (self as &mut dyn Any).downcast_mut()
    }
    pub fn is<T: Component>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }
}

pub type ComponentFactory = fn() -> Box<dyn Component>;

struct RegEntry {
    name: String,
    factory: ComponentFactory,
    addable: bool,
}

static REGISTRY: LazyLock<RwLock<Vec<RegEntry>>> = LazyLock::new(|| RwLock::new(Vec::new()));

/// Component types by name (scene files, the Add Component menu, scripts).
pub struct ComponentRegistry;

impl ComponentRegistry {
    /// Registers (or replaces) a factory; registration order is kept for [`ComponentRegistry::addable_names`].
    pub fn register(name: &str, factory: ComponentFactory, addable: bool) {
        let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
        match r.iter_mut().find(|e| e.name == name) {
            Some(e) => {
                e.factory = factory;
                e.addable = addable;
            }
            None => r.push(RegEntry { name: name.to_owned(), factory, addable }),
        }
    }

    pub fn register_type<T: Component + Default>(name: &str, addable: bool) {
        Self::register(name, || Box::new(T::default()), addable);
    }

    pub fn create(name: &str) -> Option<Box<dyn Component>> {
        let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
        r.iter().find(|e| e.name == name).map(|e| (e.factory)())
    }

    pub fn has(name: &str) -> bool {
        REGISTRY.read().unwrap_or_else(|e| e.into_inner()).iter().any(|e| e.name == name)
    }

    pub fn addable_names() -> Vec<String> {
        let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
        r.iter().filter(|e| e.addable).map(|e| e.name.clone()).collect()
    }
}
