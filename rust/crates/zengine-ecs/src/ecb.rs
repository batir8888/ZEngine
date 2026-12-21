//! Native EntityCommandBuffer (ECB) for deferred structural changes and playback into [`EcsWorld`].

use crate::Entity;
use crate::world::EcsWorld;

#[derive(Clone, Debug)]
enum Command {
    Create { placeholder_index: i32, types: Vec<i32> },
    Destroy(Entity),
    AddComponent { entity: Entity, type_index: i32, data: Vec<u8> },
    SetComponent { entity: Entity, type_index: i32, data: Vec<u8> },
    RemoveComponent { entity: Entity, type_index: i32 },
    SetEnabled { entity: Entity, type_index: i32, enabled: bool },
    AppendBuffer { entity: Entity, type_index: i32, elem_bytes: Vec<u8> },
}

/// Deferred command stream supporting placeholder entities (`index < 0`) resolved during [`EntityCommandBuffer::playback`].
#[derive(Clone, Debug, Default)]
pub struct EntityCommandBuffer {
    commands: Vec<Command>,
    next_placeholder: i32,
}

impl EntityCommandBuffer {
    pub fn new() -> Self {
        Self { commands: Vec::new(), next_placeholder: -1 }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn clear(&mut self) {
        self.commands.clear();
        self.next_placeholder = -1;
    }

    pub fn create_entity(&mut self, types: &[i32]) -> Entity {
        let ph = self.next_placeholder;
        self.next_placeholder -= 1;
        self.commands.push(Command::Create { placeholder_index: ph, types: types.to_vec() });
        Entity::new(ph, 1)
    }

    pub fn destroy_entity(&mut self, entity: Entity) {
        self.commands.push(Command::Destroy(entity));
    }

    pub fn add_component_raw(&mut self, entity: Entity, type_index: i32, data: &[u8]) {
        self.commands.push(Command::AddComponent { entity, type_index, data: data.to_vec() });
    }

    pub fn set_component_raw(&mut self, entity: Entity, type_index: i32, data: &[u8]) {
        self.commands.push(Command::SetComponent { entity, type_index, data: data.to_vec() });
    }

    pub fn remove_component(&mut self, entity: Entity, type_index: i32) {
        self.commands.push(Command::RemoveComponent { entity, type_index });
    }

    pub fn set_component_enabled(&mut self, entity: Entity, type_index: i32, enabled: bool) {
        self.commands.push(Command::SetEnabled { entity, type_index, enabled });
    }

    pub fn append_buffer_raw(&mut self, entity: Entity, type_index: i32, elem_bytes: &[u8]) {
        self.commands.push(Command::AppendBuffer { entity, type_index, elem_bytes: elem_bytes.to_vec() });
    }

    /// Replays all recorded commands into `world` and clears the buffer.
    pub fn playback(&mut self, world: &mut EcsWorld) {
        let mut created: Vec<Entity> = Vec::new();
        let resolve = |e: Entity, created: &[Entity]| -> Entity {
            if e.index < 0 {
                let slot = (-e.index - 1) as usize;
                created.get(slot).copied().unwrap_or(Entity::NULL)
            } else {
                e
            }
        };

        for cmd in self.commands.drain(..) {
            match cmd {
                Command::Create { placeholder_index, types } => {
                    let e = world.create_entity(&types);
                    let slot = (-placeholder_index - 1) as usize;
                    if created.len() <= slot {
                        created.resize(slot + 1, Entity::NULL);
                    }
                    created[slot] = e;
                }
                Command::Destroy(e) => {
                    let target = resolve(e, &created);
                    world.destroy_entity(target);
                }
                Command::AddComponent { entity, type_index, data } => {
                    let target = resolve(entity, &created);
                    if world.add_component(target, type_index) && !data.is_empty() {
                        world.set_component_raw(target, type_index, &data);
                    }
                }
                Command::SetComponent { entity, type_index, data } => {
                    let target = resolve(entity, &created);
                    world.set_component_raw(target, type_index, &data);
                }
                Command::RemoveComponent { entity, type_index } => {
                    let target = resolve(entity, &created);
                    world.remove_component(target, type_index);
                }
                Command::SetEnabled { entity, type_index, enabled } => {
                    let target = resolve(entity, &created);
                    world.set_component_enabled(target, type_index, enabled);
                }
                Command::AppendBuffer { entity, type_index, elem_bytes } => {
                    let target = resolve(entity, &created);
                    world.append_buffer_raw(target, type_index, &elem_bytes);
                }
            }
        }
        self.next_placeholder = -1;
    }
}
