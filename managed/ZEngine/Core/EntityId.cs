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

        static string QueryTypeName(Type t)
        {
            if (t == typeof(GameObject)) return "Prefab";
            if (t == typeof(Sprite)) return "Sprite";
            if (t == typeof(Texture2D) || t == typeof(Texture)) return "Texture";
            if (t == typeof(AudioClip)) return "Audio";
            if (t == typeof(Font)) return "Font";
            if (t == typeof(Material)) return "Material";
            if (t == typeof(TextAsset)) return "Text";
            if (typeof(ScriptableObject).IsAssignableFrom(t)) return "ScriptableObject";
            if (t == typeof(AnimationClip)) return "AnimationClip";
            if (typeof(TileBase).IsAssignableFrom(t)) return "Tile";
            if (t == typeof(UIElements.VisualTreeAsset)) return "VisualTreeAsset";
            if (t == typeof(UIElements.StyleSheet)) return "StyleSheet";
            return "";
        }

        static Object? InstantiateLoaded(Type requestedType, string guid, string nativeType)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (requestedType == typeof(GameObject) || (requestedType == typeof(Object) && nativeType == "Prefab"))
                return GameObject.FromPrefabRef(guid);
            if (requestedType == typeof(Sprite) || (requestedType == typeof(Object) && nativeType == "Sprite"))
                return Sprite.FromRef(guid);
            if (requestedType == typeof(Texture2D) || requestedType == typeof(Texture) || (requestedType == typeof(Object) && nativeType == "Texture"))
                return Texture2D.FromRef(guid);
            if (requestedType == typeof(AudioClip) || (requestedType == typeof(Object) && nativeType == "Audio"))
                return AudioClip.FromRef(guid);
            if (requestedType == typeof(Font) || (requestedType == typeof(Object) && nativeType == "Font"))
                return Font.FromRef(guid);
            if (requestedType == typeof(Material) || (requestedType == typeof(Object) && nativeType == "Material"))
                return Material.FromRef(guid);
            if (requestedType == typeof(TextAsset) || (requestedType == typeof(Object) && nativeType == "Text"))
                return TextAsset.FromRef(guid);
            if (typeof(ScriptableObject).IsAssignableFrom(requestedType) || (requestedType == typeof(Object) && nativeType == "ScriptableObject"))
                return ScriptableAssets.Load(requestedType == typeof(Object) ? typeof(ScriptableObject) : requestedType, guid);
            return null;
        }

        public static Object? Load(string path) => Load(path, typeof(Object));

        public static Object? Load(string path, Type systemTypeInstance)
        {
            if (string.IsNullOrEmpty(path) || systemTypeInstance == null) return null;
            string raw = Interop.Native.ServiceString("resources.find", path, QueryTypeName(systemTypeInstance));
            if (string.IsNullOrEmpty(raw)) return null;
            int bar = raw.IndexOf('|');
            string guid = bar >= 0 ? raw[..bar] : raw;
            string kind = bar >= 0 ? raw[(bar + 1)..] : "";
            Object? obj = InstantiateLoaded(systemTypeInstance, guid, kind);
            return obj != null && systemTypeInstance.IsInstanceOfType(obj) ? obj : null;
        }

        public static T? Load<T>(string path) where T : Object => Load(path, typeof(T)) as T;

        public static Object[] LoadAll(string path, Type systemTypeInstance)
        {
            if (systemTypeInstance == null) return Array.Empty<Object>();
            string raw = Interop.Native.ServiceStringLarge("resources.findAll", path ?? "", QueryTypeName(systemTypeInstance));
            if (string.IsNullOrEmpty(raw)) return Array.Empty<Object>();
            var list = new List<Object>();
            foreach (string line in raw.Split('\n', StringSplitOptions.RemoveEmptyEntries))
            {
                int bar = line.IndexOf('|');
                string guid = bar >= 0 ? line[..bar] : line;
                string kind = bar >= 0 ? line[(bar + 1)..] : "";
                if (InstantiateLoaded(systemTypeInstance, guid, kind) is { } obj && systemTypeInstance.IsInstanceOfType(obj))
                    list.Add(obj);
            }
            return list.ToArray();
        }

        public static Object[] LoadAll(string path) => LoadAll(path, typeof(Object));

        public static T[] LoadAll<T>(string path) where T : Object
        {
            var raw = LoadAll(path, typeof(T));
            var outArr = new T[raw.Length];
            for (int i = 0; i < raw.Length; i++) outArr[i] = (T)raw[i];
            return outArr;
        }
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
