using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using ZEngine.Interop;
using ZEngine.Transforms;

namespace ZEngine.Entities
{
    // Links an entity to its GameObject. `Synced` is the transform both sides last agreed on: a GameObject that moved
    // away from it updates LocalTransform, a LocalTransform that changed is written to the GameObject.
    public struct CompanionLink : IComponentData
    {
        public uint GameObjectId;
        internal LocalTransform Synced;
    }

    // How a baked entity's transform is used (accepted for compatibility with Unity bakers: GameObject entities always
    // get LocalTransform and LocalToWorld).
    [Flags]
    public enum TransformUsageFlags
    {
        None = 0,
        Renderable = 1,
        Dynamic = 2,
        WorldSpace = 4,
        NonUniformScale = 8,
        ManualOverride = 16,
    }

    // On a MonoBehaviour class: GameObjects with this component become plain entities when they are linked (see
    // GameObject.ConvertToEntity).
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class ConvertToEntityAttribute : Attribute { }

    internal interface IBaker
    {
        Type AuthoringType { get; }
        void Bake(MonoBehaviour authoring, Entity entity, EntityManager manager);
    }

    // Turns an authoring MonoBehaviour into components of its GameObject's entity. A GameObject with a baked component
    // becomes an entity by itself; the baker runs once, when that happens (or when the component is added later).
    public abstract class Baker<TAuthoring> : IBaker where TAuthoring : MonoBehaviour
    {
        Entity m_Entity;
        EntityManager? m_Manager;
        TAuthoring? m_Authoring;

        public abstract void Bake(TAuthoring authoring);

        Type IBaker.AuthoringType => typeof(TAuthoring);

        void IBaker.Bake(MonoBehaviour authoring, Entity entity, EntityManager manager)
        {
            m_Entity = entity;
            m_Manager = manager;
            m_Authoring = (TAuthoring)authoring;
            try { Bake(m_Authoring); }
            finally
            {
                m_Manager = null;
                m_Authoring = null;
            }
        }

        EntityManager Manager => m_Manager ?? throw new InvalidOperationException("Bakers can only be used inside Bake");
        TAuthoring Authoring => m_Authoring ?? throw new InvalidOperationException("Bakers can only be used inside Bake");

        protected Entity GetEntity(TransformUsageFlags flags = TransformUsageFlags.Dynamic) => m_Entity;
        protected Entity GetEntity(GameObject gameObject, TransformUsageFlags flags = TransformUsageFlags.Dynamic) => gameObject.entity;
        protected Entity GetEntity(Component component, TransformUsageFlags flags = TransformUsageFlags.Dynamic) => component.gameObject.entity;

        // An entity of its own (not linked to a GameObject).
        protected Entity CreateAdditionalEntity(TransformUsageFlags flags = TransformUsageFlags.None, bool bakingOnlyEntity = false, string entityName = "")
        {
            Entity e = Manager.CreateEntity();
            if (entityName.Length > 0) Manager.SetName(e, entityName);
            return e;
        }

        protected void AddComponent<T>(Entity entity, in T component) where T : unmanaged, IComponentData => Manager.AddComponentData(entity, component);
        protected void AddComponent<T>(Entity entity) where T : unmanaged, IComponentData => Manager.AddComponent<T>(entity);
        protected void AddComponent(Entity entity, ComponentType type) => Manager.AddComponent(entity, type);
        protected void SetComponent<T>(Entity entity, in T component) where T : unmanaged, IComponentData => Manager.SetComponentData(entity, component);
        protected void AddComponentObject(Entity entity, object component) => Manager.AddComponentObject(entity, component);
        protected DynamicBuffer<T> AddBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData => Manager.AddBuffer<T>(entity);
        protected DynamicBuffer<T> SetBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData
        {
            DynamicBuffer<T> b = Manager.HasBuffer<T>(entity) ? Manager.GetBuffer<T>(entity) : Manager.AddBuffer<T>(entity);
            b.Clear();
            return b;
        }
        protected void AppendToBuffer<T>(Entity entity, T element) where T : unmanaged, IBufferElementData => Manager.GetBuffer<T>(entity).Add(element);

        protected T? GetComponent<T>() where T : Component => Authoring.GetComponent<T>();
        protected T? GetComponent<T>(Component component) where T : Component => component.GetComponent<T>();
        protected T[] GetComponents<T>() where T : Component => Authoring.GetComponents<T>();
        protected GameObject? GetParent() => Authoring.transform.parent?.gameObject;
        protected string GetName() => Authoring.gameObject.name;
        protected bool IsActive() => Authoring.gameObject.activeInHierarchy;

        // Dependency tracking is for incremental baking; bakers run once per link here, so these do nothing.
        protected void DependsOn(Object? dependency) { }
    }

    // GameObjects as entities of the default world. A GameObject becomes an entity on first use of gameObject.entity
    // (and the GameObject methods that add component data), or by itself when it has a MonoBehaviour that implements
    // IComponentData, has a Baker or is marked [ConvertToEntity]. Its entity has the GameObject and those
    // MonoBehaviours as managed components, LocalTransform/LocalToWorld kept in sync with its Transform, and the
    // Disabled tag while it is inactive. Destroying either one destroys the other.
    internal static unsafe class Companions
    {
        static readonly Dictionary<uint, Entity> s_ByGameObject = new();
        static readonly List<MonoBehaviour> s_Pending = new();
        static readonly Dictionary<Type, bool> s_LinksByItself = new();
        static Dictionary<Type, List<IBaker>>? s_Bakers;
        static World? s_World;          // the world the links belong to
        static bool s_Unlinking;

        // Scratch of the bulk transform calls (main thread).
        static uint[] s_Ids = new uint[256];
        static LocalTransform[] s_Values = new LocalTransform[256];
        static byte[] s_States = new byte[256];

        static World? LinkWorld()
        {
            World? w = World.DefaultGameObjectInjectionWorld;
            if (w == null) return null;
            if (w != s_World)
            {
                s_ByGameObject.Clear();
                s_World = w;
                w.EntityManager.OnLinkedEntityDestroyed = OnEntityDestroyed;
            }
            return w;
        }

        internal static void OnWorldDisposing(World w)
        {
            if (w != s_World) return;
            s_ByGameObject.Clear();
            s_World = null;
        }

        internal static void Reset()
        {
            s_ByGameObject.Clear();
            s_Pending.Clear();
            s_World = null;
        }

        internal static void OnCodeUnloading()
        {
            Reset();
            s_LinksByItself.Clear();
            s_Bakers = null;
        }

        static Dictionary<Type, List<IBaker>> Bakers()
        {
            if (s_Bakers != null) return s_Bakers;
            s_Bakers = new Dictionary<Type, List<IBaker>>();
            var assemblies = new List<Assembly> { typeof(World).Assembly };
            assemblies.AddRange(ScriptHost.Assemblies);
            foreach (Assembly asm in assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types)
                {
                    if (t.IsAbstract || t.ContainsGenericParameters || !typeof(IBaker).IsAssignableFrom(t)) continue;
                    try
                    {
                        var baker = (IBaker)Activator.CreateInstance(t, nonPublic: true)!;
                        if (!s_Bakers.TryGetValue(baker.AuthoringType, out List<IBaker>? list)) s_Bakers[baker.AuthoringType] = list = new List<IBaker>();
                        list.Add(baker);
                    }
                    catch (Exception e) { Debug.LogError($"Failed to create baker {t.Name}: {(e.InnerException ?? e).Message}"); }
                }
            }
            return s_Bakers;
        }

        static bool LinksByItself(Type t)
        {
            if (s_LinksByItself.TryGetValue(t, out bool r)) return r;
            r = typeof(IComponentData).IsAssignableFrom(t) || t.IsDefined(typeof(ConvertToEntityAttribute), true);
            if (EntitiesRuntime.HasBakers)
                for (Type? b = t; !r && b != null && b != typeof(MonoBehaviour); b = b.BaseType) r = Bakers().ContainsKey(b);
            return s_LinksByItself[t] = r;
        }

        internal static bool TryGet(uint go, out Entity e)
        {
            e = default;
            return s_World is { IsCreated: true } w && s_ByGameObject.TryGetValue(go, out e) && w.EntityManager.Exists(e);
        }

        static bool Alive(MonoBehaviour mb) => mb.instance is { Destroyed: false };

        // ---- script hooks --------------------------------------------------------------------------------------------

        // A MonoBehaviour was constructed (its fields are applied after this): link its GameObject at the next ECS
        // update, or right away when something asks for the entity.
        internal static void OnScriptCreated(MonoBehaviour mb)
        {
            if (!LinksByItself(mb.GetType()) && !s_ByGameObject.ContainsKey(mb.goId)) return;
            s_Pending.Add(mb);
        }

        internal static void OnScriptDestroyed(MonoBehaviour mb)
        {
            s_Pending.Remove(mb);
            if (s_Unlinking || mb is not IComponentData || !TryGet(mb.goId, out Entity e)) return;
            EntityManager m = s_World!.EntityManager;
            int t = TypeManager.GetTypeIndex(mb.GetType());
            if (ReferenceEquals(m.GetObjectOrNull(e, t), mb)) m.RemoveComponent(e, new ComponentType { TypeIndex = t });
        }

        // Links the GameObjects of pending MonoBehaviours (each ECS phase starts with it).
        internal static void Flush()
        {
            if (s_Pending.Count == 0 || LinkWorld() == null) return;
            List<GameObject>? convert = null;
            // Link takes the other pending MonoBehaviours of the same GameObject off the list.
            while (s_Pending.Count > 0)
            {
                MonoBehaviour mb = s_Pending[^1];
                s_Pending.RemoveAt(s_Pending.Count - 1);
                if (!Alive(mb)) continue;
                if (mb.GetType().IsDefined(typeof(ConvertToEntityAttribute), true)) (convert ??= new List<GameObject>()).Add(mb.gameObject);
                if (TryGet(mb.goId, out Entity e)) AddBehaviour(e, mb);
                else Link(mb.gameObject);
            }
            if (convert != null)
                foreach (GameObject go in convert.Distinct())
                    if (go.Exists) ConvertToEntity(go, true);
        }

        static void AddBehaviour(Entity e, MonoBehaviour mb)
        {
            EntityManager m = s_World!.EntityManager;
            if (mb is IComponentData) m.AddComponentObject(e, mb);
            if (!EntitiesRuntime.HasBakers) return;
            for (Type? t = mb.GetType(); t != null && t != typeof(MonoBehaviour); t = t.BaseType)
                if (Bakers().TryGetValue(t, out List<IBaker>? bakers))
                    foreach (IBaker b in bakers)
                    {
                        try { b.Bake(mb, e, m); }
                        catch (Exception ex) { Debug.LogException(ex); }
                    }
        }

        // ---- linking -------------------------------------------------------------------------------------------------

        internal static Entity Link(GameObject go)
        {
            World w = LinkWorld() ?? throw new InvalidOperationException("GameObjects become entities in Play mode only (there is no default world)");
            if (TryGet(go.id, out Entity existing)) return existing;
            if (!go.Exists) throw new InvalidOperationException("The GameObject was destroyed");
            EntityManager m = w.EntityManager;
            Entity e = m.CreateEntity(ComponentType.ReadWrite<CompanionLink>(), ComponentType.ReadWrite<LocalTransform>(), ComponentType.ReadWrite<LocalToWorld>());
            s_ByGameObject[go.id] = e;
            m.AddComponentObject(e, go);
            m.SetName(e, go.name);
            uint id = go.id;
            LocalTransform t = LocalTransform.Identity;
            byte state;
            Native.Api.TfReadMany(&id, 1, (float*)&t, &state);
            m.SetComponentData(e, new CompanionLink { GameObjectId = id, Synced = t });
            m.SetComponentData(e, t);
            m.SetComponentData(e, new LocalToWorld { Value = t.ToMatrix() });
            if (state == 2) m.AddComponent<Disabled>(e);
            // Its MonoBehaviours become components and run their bakers (pending ones are handled here).
            foreach (MonoBehaviour mb in go.GetComponents<MonoBehaviour>())
            {
                s_Pending.Remove(mb);
                AddBehaviour(e, mb);
            }
            return e;
        }

        // Plain entity copies of a GameObject and its children (children get a Parent, objects with an enabled
        // MeshRenderer a RenderMesh); the GameObjects are destroyed unless asked to stay.
        internal static Entity ConvertToEntity(GameObject go, bool destroyGameObject)
        {
            World w = LinkWorld() ?? throw new InvalidOperationException("GameObjects become entities in Play mode only (there is no default world)");
            Entity e = Convert(w.EntityManager, go, Entity.Null);
            if (destroyGameObject) Object.Destroy(go);
            return e;
        }

        static Entity Convert(EntityManager m, GameObject go, Entity parent)
        {
            Entity linked = Link(go);
            Entity e = m.Instantiate(linked);
            m.SetName(e, go.name);
            if (parent != Entity.Null)
            {
                Transform t = go.transform;
                m.AddComponentData(e, new Parent { Value = parent });
                m.SetComponentData(e, LocalTransform.FromPositionRotationScale(t.localPosition, t.localRotation, t.localScale.x));
            }
            if (go.GetComponent<MeshRenderer>() is { enabled: true } r)
            {
                Rendering.RenderMeshUtility.AddComponents(e, m, new Rendering.RenderMesh(r.mesh, r.material)
                {
                    layer = go.layer,
                    castShadows = r.castShadows,
                    receiveShadows = r.receiveShadows,
                });
            }
            foreach (Transform child in go.transform) Convert(m, child.gameObject, e);
            return e;
        }

        // An entity linked to a GameObject was destroyed through the EntityManager: so is the GameObject.
        static void OnEntityDestroyed(Entity e, uint go)
        {
            s_ByGameObject.Remove(go);
            if (s_Unlinking) return;
            GameObject? obj = GameObject.FromId(go);
            if (obj != null) Object.Destroy(obj);
        }

        // ---- transform sync ------------------------------------------------------------------------------------------

        static void Reserve(int n)
        {
            if (s_Ids.Length >= n) return;
            // Keeps what is there: Push grows the buffers while filling them.
            int cap = Math.Max(n, s_Ids.Length * 2);
            Array.Resize(ref s_Ids, cap);
            Array.Resize(ref s_Values, cap);
            Array.Resize(ref s_States, cap);
        }

        // GameObjects that moved since the last sync update their entity's LocalTransform; dead ones lose their entity,
        // inactive ones get Disabled.
        internal static void Pull(EntityManager m, EntityQuery links)
        {
            int n = links.CalculateEntityCount();
            if (n == 0) return;
            Reserve(n);
            int linkType = TypeManager.GetTypeIndex<CompanionLink>(), localType = TypeManager.GetTypeIndex<LocalTransform>();
            int k = 0;
            ChunkIterator it = links.Chunks();
            while (it.Next(out Chunk* c))
            {
                var link = (CompanionLink*)Chunk.Column(c, c->Archetype->IndexOf(linkType));
                for (int i = 0; i < c->Count; i++) s_Ids[k++] = link[i].GameObjectId;
            }
            fixed (uint* ids = s_Ids)
            fixed (LocalTransform* values = s_Values)
            fixed (byte* states = s_States)
                Native.Api.TfReadMany(ids, n, (float*)values, states);
            List<Entity>? dead = null, disable = null, enable = null;
            k = 0;
            it = links.Chunks();
            while (it.Next(out Chunk* c))
            {
                ArchetypeData* d = c->Archetype;
                int ti = d->IndexOf(localType);
                var link = (CompanionLink*)Chunk.Column(c, d->IndexOf(linkType));
                var local = (LocalTransform*)Chunk.Column(c, ti);
                Entity* entities = Chunk.Entities(c);
                bool disabled = m.ArchetypeAt(c->ArchetypeIndex).Disabled;
                bool changed = false;
                for (int i = 0; i < c->Count; i++, k++)
                {
                    byte state = s_States[k];
                    if (state == 0)
                    {
                        (dead ??= new List<Entity>()).Add(entities[i]);
                        continue;
                    }
                    if (state == 2 && !disabled) (disable ??= new List<Entity>()).Add(entities[i]);
                    else if (state == 1 && disabled) (enable ??= new List<Entity>()).Add(entities[i]);
                    if (!Same(s_Values[k], link[i].Synced))
                    {
                        local[i] = s_Values[k];
                        link[i].Synced = s_Values[k];
                        changed = true;
                    }
                }
                if (changed) Chunk.ChangeVersions(c)[ti] = m.GlobalSystemVersion;
            }
            if (dead != null)
            {
                s_Unlinking = true;
                try
                {
                    foreach (Entity e in dead) m.DestroyEntity(e);
                }
                finally { s_Unlinking = false; }
            }
            if (disable != null) foreach (Entity e in disable) m.AddComponent<Disabled>(e);
            if (enable != null) foreach (Entity e in enable) m.RemoveComponent<Disabled>(e);
        }

        // LocalTransforms that changed since the last sync go to their GameObjects in one call.
        internal static void Push(EntityQuery links)
        {
            int linkType = TypeManager.GetTypeIndex<CompanionLink>(), localType = TypeManager.GetTypeIndex<LocalTransform>();
            int n = 0;
            ChunkIterator it = links.Chunks();
            while (it.Next(out Chunk* c))
            {
                ArchetypeData* d = c->Archetype;
                var link = (CompanionLink*)Chunk.Column(c, d->IndexOf(linkType));
                var local = (LocalTransform*)Chunk.Column(c, d->IndexOf(localType));
                for (int i = 0; i < c->Count; i++)
                {
                    if (Same(local[i], link[i].Synced)) continue;
                    Reserve(n + 1);
                    s_Ids[n] = link[i].GameObjectId;
                    s_Values[n++] = local[i];
                    link[i].Synced = local[i];
                }
            }
            if (n == 0) return;
            fixed (uint* ids = s_Ids)
            fixed (LocalTransform* values = s_Values)
                Native.Api.TfWriteMany(ids, n, (float*)values);
        }

        static bool Same(in LocalTransform a, in LocalTransform b)
        {
            // Bitwise (NaN equals itself, -0 differs from 0): 32 bytes as four longs.
            System.Diagnostics.Debug.Assert(sizeof(LocalTransform) == 32, "LocalTransform changed: update Companions.Same");
            fixed (LocalTransform* pa = &a, pb = &b)
            {
                ulong* x = (ulong*)pa, y = (ulong*)pb;
                return ((x[0] ^ y[0]) | (x[1] ^ y[1]) | (x[2] ^ y[2]) | (x[3] ^ y[3])) == 0;
            }
        }
    }

    // GameObject transforms come into the entities at the start of the simulation (after MonoBehaviour.Update) ...
    [UpdateInGroup(typeof(SimulationSystemGroup), OrderFirst = true)]
    [UpdateAfter(typeof(BeginSimulationEntityCommandBufferSystem))]
    public class CopyTransformFromGameObjectSystem : SystemBase
    {
        EntityQuery m_Links = null!;

        protected override void OnCreate()
        {
            m_Links = GetEntityQuery(new EntityQueryDesc
            {
                All = new[] { ComponentType.ReadWrite<CompanionLink>(), ComponentType.ReadWrite<LocalTransform>() },
                Options = EntityQueryOptions.IncludeDisabledEntities | EntityQueryOptions.IncludePrefab,
            });
        }

        protected override void OnUpdate()
        {
            Companions.Flush();
            m_Links.CompleteDependency();
            Companions.Pull(EntityManager, m_Links);
        }
    }

    // ... and go back to the GameObjects at its end, after the transform systems (only chunks whose LocalTransform
    // was written since).
    [UpdateInGroup(typeof(SimulationSystemGroup), OrderLast = true)]
    [UpdateAfter(typeof(TransformSystemGroup))]
    [UpdateBefore(typeof(EndSimulationEntityCommandBufferSystem))]
    public class CopyTransformToGameObjectSystem : SystemBase
    {
        EntityQuery m_Links = null!;

        protected override void OnCreate()
        {
            m_Links = GetEntityQuery(new EntityQueryDesc
            {
                All = new[] { ComponentType.ReadWrite<CompanionLink>(), ComponentType.ReadOnly<LocalTransform>() },
                Options = EntityQueryOptions.IncludeDisabledEntities | EntityQueryOptions.IncludePrefab,
            });
            m_Links.SetChangedVersionFilter(ComponentType.ReadOnly<LocalTransform>());
        }

        protected override void OnUpdate()
        {
            m_Links.CompleteDependency();
            Companions.Push(m_Links);
        }
    }

    // Pending GameObject links of the other phases (the simulation links in CopyTransformFromGameObjectSystem).
    [UpdateInGroup(typeof(InitializationSystemGroup), OrderFirst = true)]
    [UpdateAfter(typeof(BeginInitializationEntityCommandBufferSystem))]
    public class LinkGameObjectsSystem : SystemBase
    {
        protected override void OnUpdate() => Companions.Flush();
    }
}
