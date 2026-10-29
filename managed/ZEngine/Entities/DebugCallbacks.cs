using System;
using System.Reflection;
using ZEngine.Collections.LowLevel.Unsafe;

namespace ZEngine.Entities
{
    // Diagnostics: a component struct (or tag) with IDebugOnAdded has
    //     public static void OnAdded(Entity entity, in T component)
    // called after the component is added to an entity (creating or instantiating an entity with it included), with
    // its value; IDebugOnRemoved has OnRemoved, called before it is removed (destroying the entity included). They run
    // where collection safety checks are on (the editor; players with ZENGINE_JOBS_SAFETY=1) and are skipped
    // elsewhere. They are scaffolding for debugging tools, not for game logic.
    public interface IDebugOnAdded { }
    public interface IDebugOnRemoved { }

    internal unsafe delegate void RawDebugCallback(Entity entity, byte* component);

    internal static unsafe class DebugCallbacks
    {
        delegate void Typed<T>(Entity entity, in T component) where T : unmanaged;

        internal static bool Active => AtomicSafetyHandle.s_enabled;

        // The callback named `name` of a component type, checked the way the compiler would check an interface.
        internal static RawDebugCallback? Find(Type type, ComponentKind kind, Type marker, string name)
        {
            if (!marker.IsAssignableFrom(type)) return null;
            if (kind is not (ComponentKind.Data or ComponentKind.Tag))
                throw new ArgumentException($"{type.Name}: {marker.Name} is for component structs and tags");
            MethodInfo? m = type.GetMethod(name, BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(Entity), type.MakeByRefType() }, null);
            if (m == null || m.ReturnType != typeof(void) || !m.GetParameters()[1].IsIn)
                throw new ArgumentException($"{type.Name} implements {marker.Name}: it needs `public static void {name}(Entity entity, in {type.Name} component)`");
            return (RawDebugCallback)typeof(DebugCallbacks).GetMethod(nameof(Wrap), BindingFlags.NonPublic | BindingFlags.Static)!
                .MakeGenericMethod(type).Invoke(null, new object[] { m })!;
        }

        static RawDebugCallback Wrap<T>(MethodInfo method) where T : unmanaged
        {
            var typed = method.CreateDelegate<Typed<T>>();
            return (e, p) =>
            {
                T value = p != null ? *(T*)p : default;
                typed(e, in value);
            };
        }
    }

    public sealed unsafe partial class EntityManager
    {
        // OnAdded of the entity's components that have one (`only`: just that type).
        void NotifyAdded(Entity entity, int only = 0)
        {
            if (!DebugCallbacks.Active || !Exists(entity)) return;
            Archetype a = ArchetypeOf(_store->Entities + entity.Index);
            if (!a.HasDebugCallbacks) return;
            foreach (int t in a.Types)
            {
                if (only != 0 && t != only) continue;
                if (TypeManager.GetInfo(t).OnAdded is not { } callback) continue;
                callback(entity, TypeManager.GetSizeInChunk(t) > 0 ? ComponentPtr(entity, t, false) : null);
                if (!Exists(entity)) return;
            }
        }

        void NotifyAdded(ReadOnlySpan<Entity> entities)
        {
            if (!DebugCallbacks.Active) return;
            foreach (Entity e in entities) NotifyAdded(e);
        }

        // OnRemoved of the entity's components that have one (`only`: just that type), before they go.
        void NotifyRemoved(Entity entity, int only = 0)
        {
            if (!DebugCallbacks.Active || !Exists(entity)) return;
            Archetype a = ArchetypeOf(_store->Entities + entity.Index);
            if (!a.HasDebugCallbacks) return;
            foreach (int t in a.Types)
            {
                if (only != 0 && t != only) continue;
                if (TypeManager.GetInfo(t).OnRemoved is not { } callback) continue;
                callback(entity, TypeManager.GetSizeInChunk(t) > 0 ? ComponentPtr(entity, t, false) : null);
                if (!Exists(entity)) return;
            }
        }
    }
}
