//! Native EntityCommandBuffer (ECB) for deferred structural changes and playback into [`EcsWorld`].

use crate::Entity;
use crate::world::EcsWorld;

#[derive(Clone, Copy, Debug)]
enum Command {
    Create { placeholder_index: i32, types_off: u32, types_len: u32 },
    Destroy(Entity),
    AddComponent { entity: Entity, type_index: i32, data_off: u32, data_len: u32 },
    SetComponent { entity: Entity, type_index: i32, data_off: u32, data_len: u32 },
    RemoveComponent { entity: Entity, type_index: i32 },
    SetEnabled { entity: Entity, type_index: i32, enabled: bool },
    AppendBuffer { entity: Entity, type_index: i32, data_off: u32, data_len: u32 },
}

/// Deferred command stream supporting placeholder entities (`index < 0`) resolved during [`EntityCommandBuffer::playback`].
/// Variable-length payloads (`types` and raw component bytes) are packed into contiguous arenas to avoid per-command
/// heap allocations.
#[derive(Clone, Debug)]
pub struct EntityCommandBuffer {
    commands: Vec<Command>,
    types_arena: Vec<i32>,
    bytes_arena: Vec<u8>,
    created_scratch: Vec<Entity>,
    next_placeholder: i32,
}

impl Default for EntityCommandBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityCommandBuffer {
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            types_arena: Vec::new(),
            bytes_arena: Vec::new(),
            created_scratch: Vec::new(),
            next_placeholder: -1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn clear(&mut self) {
        self.commands.clear();
        self.types_arena.clear();
        self.bytes_arena.clear();
        self.next_placeholder = -1;
    }

    fn push_bytes(&mut self, data: &[u8]) -> (u32, u32) {
        let off = self.bytes_arena.len() as u32;
        self.bytes_arena.extend_from_slice(data);
        (off, data.len() as u32)
    }

    pub fn create_entity(&mut self, types: &[i32]) -> Entity {
        let ph = self.next_placeholder;
        self.next_placeholder -= 1;
        let types_off = self.types_arena.len() as u32;
        self.types_arena.extend_from_slice(types);
        self.commands.push(Command::Create { placeholder_index: ph, types_off, types_len: types.len() as u32 });
        Entity::new(ph, 1)
    }

    pub fn destroy_entity(&mut self, entity: Entity) {
        self.commands.push(Command::Destroy(entity));
    }

    pub fn add_component_raw(&mut self, entity: Entity, type_index: i32, data: &[u8]) {
        let (data_off, data_len) = self.push_bytes(data);
        self.commands.push(Command::AddComponent { entity, type_index, data_off, data_len });
    }

    pub fn set_component_raw(&mut self, entity: Entity, type_index: i32, data: &[u8]) {
        let (data_off, data_len) = self.push_bytes(data);
        self.commands.push(Command::SetComponent { entity, type_index, data_off, data_len });
    }

    pub fn remove_component(&mut self, entity: Entity, type_index: i32) {
        self.commands.push(Command::RemoveComponent { entity, type_index });
    }

    pub fn set_component_enabled(&mut self, entity: Entity, type_index: i32, enabled: bool) {
        self.commands.push(Command::SetEnabled { entity, type_index, enabled });
    }

    pub fn append_buffer_raw(&mut self, entity: Entity, type_index: i32, elem_bytes: &[u8]) {
        let (data_off, data_len) = self.push_bytes(elem_bytes);
        self.commands.push(Command::AppendBuffer { entity, type_index, data_off, data_len });
    }

    /// Replays all recorded commands into `world` and clears the buffer (retaining arena capacities).
    pub fn playback(&mut self, world: &mut EcsWorld) {
        self.created_scratch.clear();
        let resolve = |e: Entity, created: &[Entity]| -> Entity {
            if e.index < 0 {
                let slot = (-e.index - 1) as usize;
                created.get(slot).copied().unwrap_or(Entity::NULL)
            } else {
                e
            }
        };

        let mut last_create: Option<(&[i32], i32)> = None;
        for &cmd in &self.commands {
            match cmd {
                Command::Create { placeholder_index, types_off, types_len } => {
                    let types = &self.types_arena[types_off as usize..(types_off + types_len) as usize];
                    let arch = match last_create {
                        Some((last, arch)) if last == types => arch,
                        _ => {
                            let arch = world.create_archetype_from_types(types);
                            last_create = Some((types, arch));
                            arch
                        }
                    };
                    let e = world.create_entity_in_archetype(arch);
                    debug_assert_eq!(self.created_scratch.len(), (-placeholder_index - 1) as usize);
                    self.created_scratch.push(e);
                }
                Command::Destroy(e) => {
                    let target = resolve(e, &self.created_scratch);
                    world.destroy_entity(target);
                }
                Command::AddComponent { entity, type_index, data_off, data_len } => {
                    let target = resolve(entity, &self.created_scratch);
                    let data = &self.bytes_arena[data_off as usize..(data_off + data_len) as usize];
                    if world.add_component(target, type_index) && !data.is_empty() {
                        world.set_component_raw(target, type_index, data);
                    }
                }
                Command::SetComponent { entity, type_index, data_off, data_len } => {
                    let target = resolve(entity, &self.created_scratch);
                    let data = &self.bytes_arena[data_off as usize..(data_off + data_len) as usize];
                    world.set_component_raw(target, type_index, data);
                }
                Command::RemoveComponent { entity, type_index } => {
                    let target = resolve(entity, &self.created_scratch);
                    world.remove_component(target, type_index);
                }
                Command::SetEnabled { entity, type_index, enabled } => {
                    let target = resolve(entity, &self.created_scratch);
                    world.set_component_enabled(target, type_index, enabled);
                }
                Command::AppendBuffer { entity, type_index, data_off, data_len } => {
                    let target = resolve(entity, &self.created_scratch);
                    let elem_bytes = &self.bytes_arena[data_off as usize..(data_off + data_len) as usize];
                    world.append_buffer_raw(target, type_index, elem_bytes);
                }
            }
        }
        self.clear();
    }
}
