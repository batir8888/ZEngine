using System;
using System.Collections.Generic;

namespace ZEngine
{
    // The identity of an object (Object.GetEntityId), 8 bytes: the kind of object in the upper half, its id in the
    // lower one. GameObjects and components share the scene's id space; ScriptableObjects and asset objects get ids of
    // their own. Ids of destroyed objects are not reused while the scene is loaded. Store and serialize it whole
    // (ToULong/FromULong): the lower 32 bits alone do not say which object it is.
    public readonly struct EntityId : IEquatable<EntityId>, IComparable<EntityId>
    {
        internal const uint KindGameObject = 1, KindComponent = 2, KindManaged = 3;

        readonly ulong _value;

        EntityId(ulong value) { _value = value; }

        internal EntityId(uint kind, uint id) { _value = id == 0 ? 0 : (ulong)kind << 32 | id; }

        public static EntityId None => default;

        internal uint Kind => (uint)(_value >> 32);
        internal uint Id => (uint)_value;

        public bool IsValid() => _value != 0;

        public ulong ToULong() => _value;
        public static EntityId FromULong(ulong value) => new(value);

        public static bool operator ==(EntityId a, EntityId b) => a._value == b._value;
        public static bool operator !=(EntityId a, EntityId b) => a._value != b._value;
        public bool Equals(EntityId other) => _value == other._value;
        public override bool Equals(object? obj) => obj is EntityId e && _value == e._value;
        public override int GetHashCode() => _value.GetHashCode();
        public int CompareTo(EntityId other) => _value.CompareTo(other._value);
        public override string ToString() => _value.ToString(System.Globalization.CultureInfo.InvariantCulture);
    }

    public static class Resources
    {
        // The live object with this id, or null (destroyed, never existed, or an asset object nothing references).
        public static Object? EntityIdToObject(EntityId entityId) => Object.FromEntityId(entityId);

        public static T? EntityIdToObject<T>(EntityId entityId) where T : Object => Object.FromEntityId(entityId) as T;

        public static bool EntityIdIsValid(EntityId entityId) => Object.FromEntityId(entityId) != null;
    }

    public abstract partial class Object
    {
        // ScriptableObjects and asset objects: ids above the scene's (scene ids count up from 1).
        static uint s_nextManagedId = 0x80000000;
        // Managed objects whose EntityId was asked for, to find them by it (weakly: the id does not keep them alive).
        static readonly Dictionary<uint, WeakReference<Object>> s_managedById = new();
        static int s_pruneAt = 4096;

        internal static uint NextManagedId() => System.Threading.Interlocked.Increment(ref s_nextManagedId);

        public EntityId GetEntityId()
        {
            switch (this)
            {
                case GameObject: return new EntityId(EntityId.KindGameObject, id);
                case Component: return new EntityId(EntityId.KindComponent, id);
            }
            lock (s_managedById)
            {
                if (!s_managedById.ContainsKey(id))
                {
                    if (s_managedById.Count >= s_pruneAt)
                    {
                        PruneManaged();
                        s_pruneAt = Math.Max(4096, s_managedById.Count * 2);
                    }
                    s_managedById[id] = new WeakReference<Object>(this);
                }
            }
            return new EntityId(EntityId.KindManaged, id);
        }

        internal static Object? FromEntityId(EntityId e)
        {
            Object? o = null;
            switch (e.Kind)
            {
                case EntityId.KindGameObject: o = GameObject.FromId(e.Id); break;
                case EntityId.KindComponent: o = Component.FromId(e.Id); break;
                case EntityId.KindManaged:
                    lock (s_managedById)
                        if (s_managedById.TryGetValue(e.Id, out WeakReference<Object>? w)) w.TryGetTarget(out o);
                    break;
            }
            return o ? o : null;
        }

        static void PruneManaged()
        {
            var dead = new List<uint>();
            foreach (var (k, w) in s_managedById)
                if (!w.TryGetTarget(out _)) dead.Add(k);
            foreach (uint k in dead) s_managedById.Remove(k);
        }
    }
}
