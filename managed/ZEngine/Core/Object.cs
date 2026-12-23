using System;
using System.Buffers;
using System.Collections.Generic;
using ZEngine.Interop;

namespace ZEngine
{
    public enum Space { World = 0, Self = 1 }
    public enum FindObjectsInactive { Exclude = 0, Include = 1 }
    public enum FindObjectsSortMode { None = 0, InstanceID = 1 }
    public enum PrimitiveType { Cube = 0, Sphere = 1, Capsule = 2, Cylinder = 3, Plane = 4, Quad = 5 }

    // Base class for everything that lives in a scene. Mirrors the familiar "destroyed objects compare equal to null" rule.
    public abstract unsafe partial class Object
    {
        internal uint id;
        internal abstract bool Exists { get; }

        public abstract string name { get; set; }
        [Obsolete("Instance IDs are replaced by EntityId: use GetEntityId()")]
        public int GetInstanceID() => (int)id;

        public static bool operator ==(Object? a, Object? b)
        {
            bool an = ReferenceEquals(a, null) || !a.Exists;
            bool bn = ReferenceEquals(b, null) || !b.Exists;
            if (an && bn) return true;
            if (an || bn) return false;
            if (a is GameObject ga && b is GameObject gb && (ga.IsPrefabAsset || gb.IsPrefabAsset))
                return ga.IsPrefabAsset && gb.IsPrefabAsset && string.Equals(ga.prefabGuid, gb.prefabGuid, StringComparison.OrdinalIgnoreCase);
            if (a is Component ca && b is Component cb && (ca.IsPrefabAsset || cb.IsPrefabAsset))
                return ca.IsPrefabAsset && cb.IsPrefabAsset && ca.GetType() == cb.GetType()
                    && string.Equals(ca.prefabGo!.prefabGuid, cb.prefabGo!.prefabGuid, StringComparison.OrdinalIgnoreCase);
            return ReferenceEquals(a, b) || (a!.id == b!.id && a.GetType() == b.GetType());
        }
        public static bool operator !=(Object? a, Object? b) => !(a == b);
        public static implicit operator bool(Object? o) => !ReferenceEquals(o, null) && o.Exists;
        public override bool Equals(object? obj) => obj is Object o && this == o;
        public override int GetHashCode() => (int)id;
        public override string ToString() => $"{name} ({GetType().Name})";

        public static void Destroy(Object? obj)
        {
            if (ReferenceEquals(obj, null)) return;
            if (obj is GameObject go)
            {
                if (!go.IsPrefabAsset)
                {
                    Native.Api.GoDestroy(go.id);
                    Camera.InvalidateMainCache();
                }
            }
            else if (obj is Component c) { if (!c.IsPrefabAsset) c.DestroyComponent(); }
        }
        public static void Destroy(Object? obj, float delay)
        {
            if (delay <= 0f) { Destroy(obj); return; }
            ScriptHost.ScheduleDestroy(obj, delay);
        }
        public static void DestroyImmediate(Object? obj) => Destroy(obj);

        public static void DontDestroyOnLoad(Object? target)
        {
            if (ReferenceEquals(target, null) || !target.Exists) return;
            uint goId = target is GameObject go ? go.id : (target is Component c ? c.gameObject.id : 0);
            if (goId != 0)
                Native.ServiceFloat("scene.dontDestroyOnLoad", goId.ToString(System.Globalization.CultureInfo.InvariantCulture));
        }

        public static GameObject? Instantiate(GameObject original) => Instantiate(original, null);

        public static GameObject? Instantiate(GameObject original, Transform? parent)
        {
            if (ReferenceEquals(original, null) || !original.Exists) return null;
            uint parentId = parent != null ? parent.goId : 0;
            if (original.IsPrefabAsset)
            {
                uint goId = (uint)Native.ServiceValue("asset.instantiatePrefab", original.prefabGuid!, parentId != 0 ? parentId.ToString(System.Globalization.CultureInfo.InvariantCulture) : "");
                Camera.InvalidateMainCache();
                return GameObject.FromId(goId);
            }
            uint cloneId = Native.Api.GoInstantiate(original.id, parentId);
            Camera.InvalidateMainCache();
            return GameObject.FromId(cloneId);
        }

        public static GameObject? Instantiate(GameObject original, float3 position, quaternion rotation, Transform? parent = null)
        {
            GameObject? clone = Instantiate(original, parent);
            if (clone != null)
                clone.transform.SetPositionAndRotation(position, rotation);
            return clone;
        }

        // Instantiating a component clones its whole object and returns the matching component of the clone.
        public static T? Instantiate<T>(T original) where T : Component => Instantiate(original, (Transform?)null);
        public static T? Instantiate<T>(T original, Transform? parent) where T : Component
        {
            if (ReferenceEquals(original, null) || !original.Exists) return null;
            GameObject? clone = Instantiate(original.gameObject, parent);
            return clone?.GetComponent(original.GetType()) as T;
        }
        public static T? Instantiate<T>(T original, float3 position, quaternion rotation, Transform? parent = null) where T : Component
        {
            T? clone = Instantiate(original, parent);
            if (clone != null)
                clone.transform.SetPositionAndRotation(position, rotation);
            return clone;
        }

        static readonly byte[] s_zeroUtf8 = Native.Utf8("0");
        static readonly byte[] s_oneUtf8 = Native.Utf8("1");

        static void Gather<T>(List<T> into, bool includeInactive) where T : Component
        {
            if (typeof(MonoBehaviour).IsAssignableFrom(typeof(T)) && Application.isPlaying)
            {
                ScriptHost.CollectInstances(into, includeInactive);
                return;
            }
            if (Component.NativeTypeName(typeof(T)) is { } native)
            {
                if (Native.Api.BinaryOp != null)
                {
                    const int StackCap = 128;
                    uint* stackIds = stackalloc uint[StackCap];
                    byte[] flagBytes = includeInactive ? s_oneUtf8 : s_zeroUtf8;
                    int total;
                    fixed (byte* tn = Native.Id(native))
                    fixed (byte* fl = flagBytes)
                        total = Native.Api.BinaryOp(2, tn, fl, null, 0, (byte*)stackIds, StackCap * sizeof(uint));
                    if (total <= 0) return;
                    if (total <= StackCap)
                    {
                        for (int i = 0; i < total; i++)
                            if (Component.FromId(stackIds[i]) is T comp) into.Add(comp);
                        return;
                    }
                    uint[] rented = ArrayPool<uint>.Shared.Rent(total);
                    try
                    {
                        int n;
                        fixed (byte* tn = Native.Id(native))
                        fixed (byte* fl = flagBytes)
                        fixed (uint* p = rented)
                            n = Math.Min(Native.Api.BinaryOp(2, tn, fl, null, 0, (byte*)p, total * sizeof(uint)), total);
                        for (int i = 0; i < n; i++)
                            if (Component.FromId(rented[i]) is T comp) into.Add(comp);
                    }
                    finally { ArrayPool<uint>.Shared.Return(rented); }
                    return;
                }
                string raw = Native.ServiceStringLarge("scene.findComponents", native, includeInactive ? "1" : "0");
                if (string.IsNullOrEmpty(raw)) return;
                int start = 0;
                while (start < raw.Length)
                {
                    int sp = raw.IndexOf(' ', start);
                    ReadOnlySpan<char> tok = sp < 0 ? raw.AsSpan(start) : raw.AsSpan(start, sp - start);
                    if (uint.TryParse(tok, out uint cid) && Component.FromId(cid) is T comp)
                        into.Add(comp);
                    if (sp < 0) break;
                    start = sp + 1;
                }
                return;
            }
            foreach (GameObject go in GameObject.All())
            {
                if (!includeInactive && !go.activeInHierarchy) continue;
                go.CollectComponents(into);
            }
        }

        public static T[] FindObjectsByType<T>(FindObjectsSortMode sortMode) where T : Component
            => FindObjectsByType<T>(FindObjectsInactive.Exclude, sortMode);

        public static T[] FindObjectsByType<T>(FindObjectsInactive findObjectsInactive, FindObjectsSortMode sortMode) where T : Component
        {
            var list = new List<T>();
            Gather(list, findObjectsInactive == FindObjectsInactive.Include);
            if (sortMode == FindObjectsSortMode.InstanceID) list.Sort((a, b) => a.id.CompareTo(b.id));
            return list.ToArray();
        }

        public static T? FindFirstObjectByType<T>(FindObjectsInactive findObjectsInactive) where T : Component
        {
            bool includeInactive = findObjectsInactive == FindObjectsInactive.Include;
            if (typeof(MonoBehaviour).IsAssignableFrom(typeof(T)) && Application.isPlaying)
                return ScriptHost.FindFirstInstance<T>(includeInactive);
            if (Component.NativeTypeName(typeof(T)) is { } native)
            {
                string raw = Native.ServiceString("scene.findFirstComponent", native, includeInactive ? "1" : "0");
                return uint.TryParse(raw, out uint cid) && cid != 0 ? Component.FromId(cid) as T : null;
            }
            foreach (GameObject go in GameObject.All())
            {
                if (!includeInactive && !go.activeInHierarchy) continue;
                T? found = go.GetComponent<T>();
                if (found != null) return found;
            }
            return null;
        }

        public static T? FindAnyObjectByType<T>() where T : Component => FindFirstObjectByType<T>(FindObjectsInactive.Exclude);
        public static T? FindAnyObjectByType<T>(FindObjectsInactive findObjectsInactive) where T : Component => FindFirstObjectByType<T>(findObjectsInactive);
        public static T? FindObjectOfType<T>() where T : Component => FindFirstObjectByType<T>(FindObjectsInactive.Exclude);
        public static T? FindObjectOfType<T>(bool includeInactive) where T : Component
            => FindFirstObjectByType<T>(includeInactive ? FindObjectsInactive.Include : FindObjectsInactive.Exclude);
        public static T[] FindObjectsOfType<T>() where T : Component => FindObjectsByType<T>(FindObjectsInactive.Exclude, FindObjectsSortMode.None);
        public static T[] FindObjectsOfType<T>(bool includeInactive) where T : Component
            => FindObjectsByType<T>(includeInactive ? FindObjectsInactive.Include : FindObjectsInactive.Exclude, FindObjectsSortMode.None);

        public static T? FindFirstObjectByType<T>() where T : Component
            => FindFirstObjectByType<T>(FindObjectsInactive.Include);

        public static T[] FindObjectsByType<T>() where T : Component
            => FindObjectsByType<T>(FindObjectsInactive.Include, FindObjectsSortMode.None);
    }
}
