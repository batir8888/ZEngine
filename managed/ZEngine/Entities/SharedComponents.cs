using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using ZEngine.Collections;

namespace ZEngine.Entities
{
    // The values of one shared component type in a world: index 0 is default(T), the others are added on first use and
    // kept while the world lives (archetypes refer to them by index).
    internal abstract class SharedValues
    {
        public abstract int Count { get; }
        public abstract object GetBoxed(int index);
        public abstract int IndexOfBoxed(object value);
    }

    internal sealed class SharedValues<T> : SharedValues where T : struct
    {
        // Read by jobs through ArchetypeChunk while the main thread may add values: List growth swaps in a copy, so a
        // reader sees an array that holds every index handed out before.
        internal readonly List<T> Values = new() { default };
        readonly Dictionary<T, int> m_Index = new(EqualityComparer<T>.Default) { [default] = 0 };

        public override int Count => Values.Count;
        public override object GetBoxed(int index) => Values[index];
        public override int IndexOfBoxed(object value) => IndexOf((T)value, true);

        // The value's index; a new value gets one when `add`, else -1.
        public int IndexOf(in T value, bool add)
        {
            if (m_Index.TryGetValue(value, out int i)) return i;
            if (!add) return -1;
            i = Values.Count;
            Values.Add(value);
            m_Index[value] = i;
            return i;
        }
    }

    internal sealed class SharedComponentStore
    {
        readonly Dictionary<int, SharedValues> m_ByType = new();

        internal SharedValues<T> Of<T>() where T : struct
        {
            int t = TypeManager.GetTypeIndex<T>();
            if (!m_ByType.TryGetValue(t, out SharedValues? v)) m_ByType[t] = v = new SharedValues<T>();
            return (SharedValues<T>)v;
        }

        // By type index (command buffer playback, untyped access).
        internal SharedValues Of(int typeIndex)
        {
            if (!m_ByType.TryGetValue(typeIndex, out SharedValues? v))
                m_ByType[typeIndex] = v = (SharedValues)Activator.CreateInstance(typeof(SharedValues<>).MakeGenericType(TypeManager.GetType(typeIndex)))!;
            return v;
        }

        internal int Count
        {
            get
            {
                int n = 0;
                foreach (SharedValues v in m_ByType.Values) n += v.Count;
                return n;
            }
        }

        internal static SharedComponentStore FromHandle(nint handle) => (SharedComponentStore)GCHandle.FromIntPtr(handle).Target!;
    }

    public sealed unsafe partial class EntityManager
    {
        static int SharedType<T>() where T : struct, ISharedComponentData => TypeManager.GetTypeIndex<T>();

        // Adds the shared component with this value (or sets the value when the entity has it).
        public void AddSharedComponent<T>(Entity entity, T value) where T : struct, ISharedComponentData
        {
            int t = SharedType<T>();
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (!a.Has(t)) a = WithType(a, t);
            Move(entity, loc, WithSharedValue(a, t, m_Shared.Of<T>().IndexOf(value, true)));
        }

        public void AddSharedComponent<T>(EntityQuery query, T value) where T : struct, ISharedComponentData
        {
            using NativeArray<Entity> all = query.ToEntityArray(Allocator.Temp);
            for (int i = 0; i < all.Length; i++) AddSharedComponent(all[i], value);
        }

        // Moves the entity to the chunks of the new value.
        public void SetSharedComponent<T>(Entity entity, T value) where T : struct, ISharedComponentData
        {
            int t = SharedType<T>();
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (!a.Has(t)) throw new ArgumentException($"{entity} has no {typeof(T).Name}");
            Move(entity, loc, WithSharedValue(a, t, m_Shared.Of<T>().IndexOf(value, true)));
        }

        public void SetSharedComponent<T>(EntityQuery query, T value) where T : struct, ISharedComponentData
        {
            using NativeArray<Entity> all = query.ToEntityArray(Allocator.Temp);
            for (int i = 0; i < all.Length; i++) SetSharedComponent(all[i], value);
        }

        public T GetSharedComponent<T>(Entity entity) where T : struct, ISharedComponentData
        {
            int v = ArchetypeOf(Locate(entity)).SharedValueOf(SharedType<T>());
            if (v < 0) throw new ArgumentException($"{entity} has no {typeof(T).Name}");
            return m_Shared.Of<T>().Values[v];
        }

        // The reference engine's names for shared components that hold references (here the same calls).
        public void AddSharedComponentManaged<T>(Entity entity, T value) where T : struct, ISharedComponentData => AddSharedComponent(entity, value);
        public void SetSharedComponentManaged<T>(Entity entity, T value) where T : struct, ISharedComponentData => SetSharedComponent(entity, value);
        public T GetSharedComponentManaged<T>(Entity entity) where T : struct, ISharedComponentData => GetSharedComponent<T>(entity);

        // Every value of the type the world has seen, the default first.
        public void GetAllUniqueSharedComponents<T>(List<T> values) where T : struct, ISharedComponentData
        {
            values.Clear();
            values.AddRange(m_Shared.Of<T>().Values);
        }

        public void GetAllUniqueSharedComponentsManaged<T>(List<T> values) where T : struct, ISharedComponentData => GetAllUniqueSharedComponents(values);

        public int GetSharedComponentCount() => m_Shared.Count;

        public SharedComponentTypeHandle<T> GetSharedComponentTypeHandle<T>() where T : struct, ISharedComponentData => new(SharedType<T>());

        // Command buffer playback: a boxed value by type index.
        internal void SetSharedComponentBoxed(Entity entity, int typeIndex, object value, bool add)
        {
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (!a.Has(typeIndex))
            {
                if (!add) throw new ArgumentException($"{entity} has no {TypeManager.GetType(typeIndex).Name}");
                a = WithType(a, typeIndex);
            }
            Move(entity, loc, WithSharedValue(a, typeIndex, m_Shared.Of(typeIndex).IndexOfBoxed(value)));
        }
    }

    // Access to a shared component of ArchetypeChunk (IJobChunk, chunk loops).
    public readonly struct SharedComponentTypeHandle<T> where T : struct, ISharedComponentData
    {
        internal readonly int m_TypeIndex;
        internal SharedComponentTypeHandle(int typeIndex) { m_TypeIndex = typeIndex; }

        public void Update(ref SystemState state) { }
        public void Update(SystemBase system) { }
    }
}
