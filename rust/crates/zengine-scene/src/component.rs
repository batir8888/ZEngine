use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

use zengine_core::{FastMap, ObjectId};

use crate::storage::ComponentStorage;
use crate::{Archive, ReadArchive};

/// A component attached to a GameObject (the Transform is not one: it lives inside the object).
///
/// Components are plain data plus a property description; systems (rendering, physics, scripts) read and
/// write them through the [`crate::Scene`], which keeps each type in its own dense array.
pub trait Component: Any + Send + ComponentStorage {
    /// The serialized type name ("MeshRenderer", "Script", ...).
    fn type_name(&self) -> &'static str;
    /// Describe serialized properties for read-only consumers (save, cloning, Inspector schema, property reads).
    fn describe_read(&self, _ar: &mut dyn ReadArchive) {}
    /// Describe serialized properties for mutable consumers (load, Inspector edits, animation, property writes).
    fn describe(&mut self, _ar: &mut dyn Archive) {}
    /// Optional direct in-memory clone of serialized state (leaving runtime-only fields at defaults), used by
    /// `SceneSerializer::clone_subtree` to bypass `CopyArchive` + `ComponentRegistry` (backlog C-2.1).
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        None
    }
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

struct RegState {
    entries: Vec<RegEntry>,
    by_name: FastMap<String, usize>,
}

static REGISTRY: LazyLock<RwLock<RegState>> =
    LazyLock::new(|| RwLock::new(RegState { entries: Vec::new(), by_name: FastMap::default() }));
static REG_VERSION: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Lock-free thread-local snapshot of `ComponentRegistry` factories (backlog C-2.1).
    static LOCAL_FACTORIES: RefCell<(u64, FastMap<String, ComponentFactory>)> =
        RefCell::new((0, FastMap::default()));
}

/// Component types by name (scene files, the Add Component menu, scripts).
pub struct ComponentRegistry;

impl ComponentRegistry {
    /// Registers (or replaces) a factory; registration order is kept for [`ComponentRegistry::addable_names`].
    pub fn register(name: &str, factory: ComponentFactory, addable: bool) {
        let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
        if let Some(&idx) = r.by_name.get(name) {
            r.entries[idx].factory = factory;
            r.entries[idx].addable = addable;
        } else {
            let idx = r.entries.len();
            r.entries.push(RegEntry { name: name.to_owned(), factory, addable });
            r.by_name.insert(name.to_owned(), idx);
        }
        REG_VERSION.fetch_add(1, Ordering::Release);
    }

    pub fn register_type<T: Component + Default>(name: &str, addable: bool) {
        Self::register(name, || Box::new(T::default()), addable);
    }

    #[inline]
    fn lookup_factory(name: &str) -> Option<ComponentFactory> {
        let ver = REG_VERSION.load(Ordering::Acquire);
        LOCAL_FACTORIES.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.0 != ver {
                let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
                cache.1.clear();
                cache.1.reserve(r.entries.len());
                for e in &r.entries {
                    cache.1.insert(e.name.clone(), e.factory);
                }
                cache.0 = ver;
            }
            cache.1.get(name).copied()
        })
    }

    pub fn create(name: &str) -> Option<Box<dyn Component>> {
        Self::lookup_factory(name).map(|f| f())
    }

    pub fn has(name: &str) -> bool {
        Self::lookup_factory(name).is_some()
    }

    pub fn addable_names() -> Vec<String> {
        let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
        r.entries.iter().filter(|e| e.addable).map(|e| e.name.clone()).collect()
    }
}
