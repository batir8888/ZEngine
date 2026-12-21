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
        public bool TryGetComponentData<T>(out T data) where T : unmanaged, IComponentData
        {
            if (Companions.TryGet(id, out Entity e) && Manager.HasComponent<T>(e))
            {
                data = Manager.GetComponentData<T>(e);
                return true;
            }
            data = default;
            return false;
        }
        public void SetComponentData<T>(T data) where T : unmanaged, IComponentData => Manager.SetComponentData(entity, data);
        public ref T GetComponentDataRW<T>() where T : unmanaged, IComponentData => ref Manager.GetComponentDataRW<T>(entity);
        public bool HasComponentData<T>() => Companions.TryGet(id, out Entity e) && Manager.HasComponent<T>(e);
        public bool RemoveComponentData<T>() => Companions.TryGet(id, out Entity e) && Manager.RemoveComponent<T>(e);
        public DynamicBuffer<T> AddBuffer<T>() where T : unmanaged, IBufferElementData => Manager.AddBuffer<T>(entity);
        public DynamicBuffer<T> GetBuffer<T>() where T : unmanaged, IBufferElementData => Manager.GetBuffer<T>(entity);

        // Explicitly links this GameObject to an Entity in the default world (idempotent).
        public Entity LinkEntity() => Companions.Link(this);

        // Sends a typed unmanaged event into the default ECS world's event bus (readable via `SystemAPI.Events<T>()`).
        public void SendEntityEvent<T>(in T evt) where T : unmanaged
        {
            World w = World.DefaultGameObjectInjectionWorld
                ?? throw new System.InvalidOperationException("Events require an active default ECS world (Play mode).");
            w.SendEvent(evt);
        }

        // Reads current-frame events of type `T` from the default ECS world's event bus.
        public T[] ReadEntityEvents<T>() where T : unmanaged =>
            World.DefaultGameObjectInjectionWorld is { IsCreated: true } w ? w.ReadEvents<T>() : System.Array.Empty<T>();

        // Turns this GameObject and its children into plain entities (children get a Parent, enabled MeshRenderers become
        // RenderMesh components drawn via GPU instancing) and, unless asked to keep it, destroys the GameObject.
        public Entity ConvertToEntity(bool destroyGameObject = true) => Companions.ConvertToEntity(this, destroyGameObject);
    }

    public partial class Component
    {
        // The entity of this component's GameObject.
        public Entity entity => gameObject.entity;
    }
}
