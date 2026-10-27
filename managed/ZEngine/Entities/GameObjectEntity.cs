using ZEngine.Entities;

namespace ZEngine
{
    // ECS for all: every GameObject can be an entity of the default world (see Entities.Companions).
    public sealed partial class GameObject
    {
        // The GameObject's entity (made on first use, Play mode only).
        public Entity entity => Companions.Link(this);

        // Whether the GameObject is an entity already (without making it one).
        public bool hasEntity => Companions.TryGet(id, out _);

        static EntityManager Manager => World.DefaultGameObjectInjectionWorld?.EntityManager
            ?? throw new System.InvalidOperationException("GameObjects become entities in Play mode only (there is no default world)");

        public void AddComponentData<T>(T data) where T : unmanaged, IComponentData => Manager.AddComponentData(entity, data);
        public void AddComponentData<T>() where T : unmanaged, IComponentData => Manager.AddComponent<T>(entity);
        public T GetComponentData<T>() where T : unmanaged, IComponentData => Manager.GetComponentData<T>(entity);
        public void SetComponentData<T>(T data) where T : unmanaged, IComponentData => Manager.SetComponentData(entity, data);
        public ref T GetComponentDataRW<T>() where T : unmanaged, IComponentData => ref Manager.GetComponentDataRW<T>(entity);
        public bool HasComponentData<T>() => Companions.TryGet(id, out Entity e) && Manager.HasComponent<T>(e);
        public bool RemoveComponentData<T>() => Companions.TryGet(id, out Entity e) && Manager.RemoveComponent<T>(e);
        public DynamicBuffer<T> AddBuffer<T>() where T : unmanaged, IBufferElementData => Manager.AddBuffer<T>(entity);
        public DynamicBuffer<T> GetBuffer<T>() where T : unmanaged, IBufferElementData => Manager.GetBuffer<T>(entity);

        // Turns this GameObject and its children into plain entities (children get a Parent) and, unless asked to
        // keep it, destroys the GameObject. Plain entities are not drawn by the renderer yet.
        public Entity ConvertToEntity(bool destroyGameObject = true) => Companions.ConvertToEntity(this, destroyGameObject);
    }

    public partial class Component
    {
        // The entity of this component's GameObject.
        public Entity entity => gameObject.entity;
    }
}
