//! Component type metadata and built-in `#[repr(C)]` ECS components shared between Rust and C#.

use std::any::TypeId;
use std::collections::HashMap;
use std::mem::{align_of, size_of};

use zengine_math::{Mat4, Quat, Vec3};

use crate::Entity;

/// Storage category of an ECS component type (numeric values match C# `ZEngine.Entities.ComponentKind`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Unmanaged = 0,
    Tag = 1,
    Buffer = 2,
    Shared = 3,
    Managed = 4,
}

impl ComponentKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Unmanaged),
            1 => Some(Self::Tag),
            2 => Some(Self::Buffer),
            3 => Some(Self::Shared),
            4 => Some(Self::Managed),
            _ => None,
        }
    }
}

/// Static descriptor of one registered component type.
#[derive(Clone, Debug)]
pub struct ComponentTypeInfo {
    pub index: i32,
    pub name: String,
    pub kind: ComponentKind,
    /// Bytes per entity stored inside a 16 KiB chunk column (0 for tags, shared, managed; `size_of::<BufferHeader>()` for buffers).
    pub size_in_chunk: i32,
    /// Element byte size for `ComponentKind::Buffer` (0 for non-buffer types).
    pub element_size: i32,
    pub align: i32,
    pub enableable: bool,
}

// ------------------------------------------------------------------ Built-in #[repr(C)] components

/// Local transform matching C# `ZEngine.Transforms.LocalTransform` (Position: float3, Scale: float, Rotation: quaternion).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalTransform {
    pub position: Vec3,
    pub scale: f32,
    pub rotation: Quat,
}

impl Default for LocalTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl LocalTransform {
    pub const IDENTITY: Self = Self { position: Vec3::ZERO, scale: 1.0, rotation: Quat::IDENTITY };

    #[inline]
    pub fn from_position(position: Vec3) -> Self {
        Self { position, ..Self::IDENTITY }
    }

    #[inline]
    pub fn from_prs(position: Vec3, rotation: Quat, scale: f32) -> Self {
        Self { position, scale, rotation }
    }

    #[inline]
    pub fn to_matrix(self) -> Mat4 {
        if self.scale == 1.0 && self.rotation == Quat::IDENTITY {
            return Mat4::from_translation(self.position);
        }
        Mat4::trs(self.position, self.rotation, Vec3::new(self.scale, self.scale, self.scale))
    }
}

/// World-space transform matrix matching C# `ZEngine.Transforms.LocalToWorld`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalToWorld {
    pub value: Mat4,
}

impl Default for LocalToWorld {
    fn default() -> Self {
        Self { value: Mat4::IDENTITY }
    }
}

/// Parent entity reference matching C# `ZEngine.Transforms.Parent`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parent {
    pub value: Entity,
}

/// Link between an ECS entity and a `Scene` GameObject (`ObjectId`), matching C# `CompanionLink`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompanionLink {
    pub game_object_id: u32,
    pub synced: LocalTransform,
}

/// Tag component marking a disabled entity (excluded from default queries and rendering).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Disabled;

/// Tag component marking a prefab entity (excluded from default queries and rendering).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Prefab;

/// Built-in shared-component handle for `RenderMesh` (value index stored in `ArchetypeData::shared_values`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RenderMeshKey;

// ------------------------------------------------------------------ Built-in type indices

/// Well-known type indices registered at startup in every [`TypeRegistry`].
#[derive(Clone, Copy, Debug)]
pub struct BuiltinTypes {
    pub local_transform: i32,
    pub local_to_world: i32,
    pub parent: i32,
    pub companion_link: i32,
    pub disabled: i32,
    pub prefab: i32,
    pub render_mesh: i32,
}

/// Per-process or per-world component type registry (append-only, stable 0-based indices).
#[derive(Clone, Debug)]
pub struct TypeRegistry {
    infos: Vec<ComponentTypeInfo>,
    by_name: HashMap<String, i32>,
    by_rust_id: HashMap<TypeId, i32>,
    pub builtin: BuiltinTypes,
}

impl Default for TypeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeRegistry {
    pub fn new() -> Self {
        let mut reg = Self {
            infos: Vec::new(),
            by_name: HashMap::new(),
            by_rust_id: HashMap::new(),
            builtin: BuiltinTypes {
                local_transform: 0,
                local_to_world: 1,
                parent: 2,
                companion_link: 3,
                disabled: 4,
                prefab: 5,
                render_mesh: 6,
            },
        };
        reg.builtin.local_transform = reg.register_rust_named::<LocalTransform>(
            "ZEngine.Transforms.LocalTransform",
            ComponentKind::Unmanaged,
            false,
        );
        reg.builtin.local_to_world =
            reg.register_rust_named::<LocalToWorld>("ZEngine.Transforms.LocalToWorld", ComponentKind::Unmanaged, false);
        reg.builtin.parent =
            reg.register_rust_named::<Parent>("ZEngine.Transforms.Parent", ComponentKind::Unmanaged, false);
        reg.builtin.companion_link =
            reg.register_rust_named::<CompanionLink>("ZEngine.Entities.CompanionLink", ComponentKind::Unmanaged, false);
        reg.builtin.disabled =
            reg.register_rust_named::<Disabled>("ZEngine.Entities.Disabled", ComponentKind::Tag, false);
        reg.builtin.prefab = reg.register_rust_named::<Prefab>("ZEngine.Entities.Prefab", ComponentKind::Tag, false);
        reg.builtin.render_mesh =
            reg.register_rust_named::<RenderMeshKey>("ZEngine.Rendering.RenderMesh", ComponentKind::Shared, false);
        reg
    }

    pub fn register_rust<T: 'static>(&mut self, kind: ComponentKind, enableable: bool) -> i32 {
        let tid = TypeId::of::<T>();
        if let Some(&idx) = self.by_rust_id.get(&tid) {
            return idx;
        }
        let name = std::any::type_name::<T>().to_owned();
        self.register_rust_named::<T>(&name, kind, enableable)
    }

    pub fn register_rust_named<T: 'static>(&mut self, name: &str, kind: ComponentKind, enableable: bool) -> i32 {
        let tid = TypeId::of::<T>();
        if let Some(&idx) = self.by_rust_id.get(&tid) {
            return idx;
        }
        let size_in_chunk = match kind {
            ComponentKind::Unmanaged => size_of::<T>() as i32,
            ComponentKind::Buffer => size_of::<crate::chunk::BufferHeader>() as i32,
            ComponentKind::Tag | ComponentKind::Shared | ComponentKind::Managed => 0,
        };
        let element_size = if kind == ComponentKind::Buffer { size_of::<T>() as i32 } else { 0 };
        let idx = self.register_raw(name, kind, size_in_chunk, element_size, align_of::<T>() as i32, enableable);
        self.by_rust_id.insert(tid, idx);
        idx
    }

    /// Registers (or returns existing) component type by name and layout (used by C# interop).
    pub fn register_raw(
        &mut self,
        name: &str,
        kind: ComponentKind,
        size_in_chunk: i32,
        element_size: i32,
        align: i32,
        enableable: bool,
    ) -> i32 {
        if let Some(&idx) = self.by_name.get(name) {
            return idx;
        }
        let idx = self.infos.len() as i32;
        self.infos.push(ComponentTypeInfo {
            index: idx,
            name: name.to_owned(),
            kind,
            // Buffer columns always contain native headers, regardless of the script's element layout.
            size_in_chunk: if kind == ComponentKind::Buffer {
                size_of::<crate::chunk::BufferHeader>() as i32
            } else {
                size_in_chunk.max(0)
            },
            element_size: if kind == ComponentKind::Buffer { element_size.max(0) } else { 0 },
            align: align.max(1),
            enableable,
        });
        self.by_name.insert(name.to_owned(), idx);
        idx
    }

    #[inline]
    pub fn get(&self, index: i32) -> Option<&ComponentTypeInfo> {
        self.infos.get(index as usize)
    }

    #[inline]
    pub fn index_of_rust<T: 'static>(&self) -> Option<i32> {
        self.by_rust_id.get(&TypeId::of::<T>()).copied()
    }

    #[inline]
    pub fn index_of_name(&self, name: &str) -> Option<i32> {
        self.by_name.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.infos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.infos.is_empty()
    }
}

const _: () = assert!(size_of::<Entity>() == 8);
const _: () = assert!(size_of::<LocalTransform>() == 32);
const _: () = assert!(size_of::<LocalToWorld>() == 64);
const _: () = assert!(size_of::<Parent>() == 8);
const _: () = assert!(size_of::<CompanionLink>() == 36);
