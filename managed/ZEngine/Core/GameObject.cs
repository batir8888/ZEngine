using System;
using System.Buffers;
using System.Collections.Generic;
using ZEngine.Interop;

namespace ZEngine
{
    public sealed unsafe partial class GameObject : Object
    {
        static readonly Dictionary<uint, GameObject> s_cache = new();
        static int s_pruneAt = 20000;
        static readonly Dictionary<string, GameObject> s_prefabs = new();
        Transform? _transform;
        internal string? prefabGuid;
        string? _prefabName;

        internal bool IsPrefabAsset => id == 0 && !string.IsNullOrEmpty(prefabGuid);

        GameObject(uint id) { this.id = id; }

        GameObject(string prefabGuid, string prefabName)
        {
            this.id = 0;
            this.prefabGuid = prefabGuid;
            _prefabName = prefabName;
        }

        internal static GameObject? FromPrefabRef(string? guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (s_prefabs.TryGetValue(guid, out GameObject? cached)) return cached;
            string path = Native.ServiceString("asset.pathFromRef", guid);
            var go = new GameObject(guid, AssetPathHelper.NameOf(path));
            s_prefabs[guid] = go;
            return go;
        }

        public GameObject() : this("GameObject") { }

        public GameObject(string name)
        {
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256))) id = Native.Api.GoCreate(sn, 0);
            else fixed (byte* n = Native.Utf8(name)) id = Native.Api.GoCreate(n, 0);
            s_cache[id] = this;
        }

        public GameObject(string name, params Type[] components) : this(name)
        {
            foreach (Type t in components) AddComponent(t);
        }

        internal static GameObject? FromId(uint id)
        {
            if (id == 0) return null;
            if (s_cache.TryGetValue(id, out GameObject? go)) return go;
            if (Native.Api.GoExists(id) == 0) return null;
            go = new GameObject(id);
            if (s_cache.Count >= s_pruneAt)
            {
                Prune();
                s_pruneAt = Math.Max(20000, s_cache.Count * 2);
            }
            s_cache[id] = go;
            return go;
        }

        static void Prune()
        {
            var dead = new List<uint>();
            foreach (var kv in s_cache) if (!kv.Value.Exists) dead.Add(kv.Key);
            foreach (uint k in dead) s_cache.Remove(k);
        }

        internal static void ClearCache()
        {
            s_cache.Clear();
            s_pruneAt = 20000;
            s_prefabs.Clear();
        }

        internal override bool Exists => id != 0 ? Native.Api.GoExists(id) != 0 : !string.IsNullOrEmpty(prefabGuid);

        public override string name
        {
            get => IsPrefabAsset ? (_prefabName ?? "") : Native.Read(Native.Api.GoGetName, id);
            set
            {
                if (IsPrefabAsset) { _prefabName = value ?? ""; return; }
                byte* sp = stackalloc byte[256];
                if (Native.TryUtf8(value, new Span<byte>(sp, 256))) Native.Api.GoSetName(id, sp);
                else fixed (byte* p = Native.Utf8(value)) Native.Api.GoSetName(id, p);
            }
        }

        public string tag
        {
            get => Native.Read(Native.Api.GoGetTag, id);
            set
            {
                byte* sp = stackalloc byte[256];
                if (Native.TryUtf8(value, new Span<byte>(sp, 256))) Native.Api.GoSetTag(id, sp);
                else fixed (byte* p = Native.Utf8(value)) Native.Api.GoSetTag(id, p);
                Camera.InvalidateMainCache();
            }
        }

        public int layer
        {
            get => Native.Api.GoGetLayer(id);
            set => Native.Api.GoSetLayer(id, value);
        }

        public bool activeSelf => Native.Api.GoGetActiveSelf(id) != 0;
        public bool activeInHierarchy => Native.Api.GoGetActiveInHierarchy(id) != 0;
        public void SetActive(bool value)
        {
            Native.Api.GoSetActive(id, value ? 1 : 0);
            Camera.InvalidateMainCache();
        }
        public bool CompareTag(string t)
        {
            if (t == null) return false;
            byte* buf = stackalloc byte[256];
            int n = Native.Api.GoGetTag(id, buf, 256);
            if (n < 256)
            {
                byte* want = stackalloc byte[256];
                if (Native.TryUtf8(t, new Span<byte>(want, 256)))
                {
                    int wantLen = new ReadOnlySpan<byte>(want, 256).IndexOf((byte)0);
                    return wantLen == n && new ReadOnlySpan<byte>(buf, n).SequenceEqual(new ReadOnlySpan<byte>(want, wantLen));
                }
                return false;
            }
            return tag == t;
        }

        public Transform transform
        {
            get
            {
                if (ReferenceEquals(_transform, null))
                    _transform = (Transform?)Component.FromId(Native.Api.GoComponentAt(id, 0))!;
                return _transform;
            }
        }

        public GameObject gameObject => this;

        // ---- components ----------------------------------------------------------
        public T? GetComponent<T>() where T : Component
        {
            if (typeof(T) == typeof(Transform)) return (T)(object)transform;
            if (typeof(MonoBehaviour).IsAssignableFrom(typeof(T)) && Application.isPlaying)
            {
                T? fast = ScriptHost.FindOnGameObject<T>(id);
                if (fast != null) return fast;
            }
            int n = Native.Api.GoComponentCount(id);
            for (int i = 0; i < n; i++)
            {
                Component? c = Component.FromId(Native.Api.GoComponentAt(id, i));
                if (c is T t) return t;
            }
            return null;
        }

        public Component? GetComponent(Type type)
        {
            int n = Native.Api.GoComponentCount(id);
            for (int i = 0; i < n; i++)
            {
                Component? c = Component.FromId(Native.Api.GoComponentAt(id, i));
                if (c != null && type.IsInstanceOfType(c)) return c;
            }
            return null;
        }

        public T[] GetComponents<T>() where T : Component
        {
            var list = new List<T>();
            CollectComponents(list);
            return list.ToArray();
        }

        public void GetComponents<T>(List<T> results) where T : Component
        {
            results.Clear();
            CollectComponents(results);
        }

        public bool TryGetComponent<T>(out T? component) where T : Component
        {
            component = GetComponent<T>();
            return component != null;
        }

        public T? GetComponentInChildren<T>() where T : Component
        {
            T? self = GetComponent<T>();
            if (self != null) return self;
            Transform tr = transform;
            for (int i = 0; i < tr.childCount; i++)
            {
                T? c = tr.GetChild(i).gameObject.GetComponentInChildren<T>();
                if (c != null) return c;
            }
            return null;
        }

        public T? GetComponentInParent<T>() where T : Component
        {
            for (Transform? t = transform; t != null; t = t.parent)
            {
                T? c = t.gameObject.GetComponent<T>();
                if (c != null) return c;
            }
            return null;
        }

        public Component[] GetComponents(Type type)
        {
            var list = new List<Component>();
            int n = Native.Api.GoComponentCount(id);
            for (int i = 0; i < n; i++)
            {
                Component? c = Component.FromId(Native.Api.GoComponentAt(id, i));
                if (c != null && type.IsInstanceOfType(c)) list.Add(c);
            }
            return list.ToArray();
        }

        // Components of this object and its descendants in depth-first order; inactive objects only on request.
        public T[] GetComponentsInChildren<T>(bool includeInactive = false) where T : Component
        {
            var list = new List<T>();
            CollectInChildren(transform, includeInactive, list);
            return list.ToArray();
        }

        public void GetComponentsInChildren<T>(List<T> results) where T : Component => GetComponentsInChildren(false, results);

        public void GetComponentsInChildren<T>(bool includeInactive, List<T> results) where T : Component
        {
            results.Clear();
            CollectInChildren(transform, includeInactive, results);
        }

        internal void CollectComponents<T>(List<T> into) where T : Component
        {
            int n = Native.Api.GoComponentCount(id);
            for (int i = 0; i < n; i++)
                if (Component.FromId(Native.Api.GoComponentAt(id, i)) is T t) into.Add(t);
        }

        static void CollectInChildren<T>(Transform tr, bool includeInactive, List<T> into) where T : Component
        {
            GameObject go = tr.gameObject;
            if (!includeInactive && !go.activeSelf) return;
            go.CollectComponents(into);
            int children = tr.childCount;
            for (int i = 0; i < children; i++) CollectInChildren(tr.GetChild(i), includeInactive, into);
        }

        // Components of this object and its ancestors, nearest first.
        public T[] GetComponentsInParent<T>(bool includeInactive = false) where T : Component
        {
            var list = new List<T>();
            GetComponentsInParent(includeInactive, list);
            return list.ToArray();
        }

        public void GetComponentsInParent<T>(List<T> results) where T : Component => GetComponentsInParent(false, results);

        public void GetComponentsInParent<T>(bool includeInactive, List<T> results) where T : Component
        {
            results.Clear();
            for (Transform? t = transform; t != null; t = t.parent)
            {
                GameObject go = t.gameObject;
                if (!includeInactive && !go.activeSelf) continue;
                go.CollectComponents(results);
            }
        }

        public T? GetComponentInChildren<T>(bool includeInactive) where T : Component
        {
            if (includeInactive || activeSelf)
            {
                T? self = GetComponent<T>();
                if (self != null) return self;
            }
            Transform tr = transform;
            int children = tr.childCount;
            for (int i = 0; i < children; i++)
            {
                Transform child = tr.GetChild(i);
                if (!includeInactive && !child.gameObject.activeSelf) continue;
                T? c = child.gameObject.GetComponentInChildren<T>(includeInactive);
                if (c != null) return c;
            }
            return null;
        }

        public T? GetComponentInParent<T>(bool includeInactive) where T : Component
        {
            for (Transform? t = transform; t != null; t = t.parent)
            {
                GameObject go = t.gameObject;
                if (!includeInactive && !go.activeSelf) continue;
                T? c = go.GetComponent<T>();
                if (c != null) return c;
            }
            return null;
        }

        public Component? GetComponentInChildren(Type type, bool includeInactive = false)
        {
            if (includeInactive || activeSelf)
            {
                Component? self = GetComponent(type);
                if (self != null) return self;
                Transform tr = transform;
                for (int i = 0; i < tr.childCount; i++)
                {
                    Component? c = tr.GetChild(i).gameObject.GetComponentInChildren(type, includeInactive);
                    if (c != null) return c;
                }
            }
            return null;
        }

        public Component? GetComponentInParent(Type type, bool includeInactive = false)
        {
            for (Transform? t = transform; t != null; t = t.parent)
            {
                if (!includeInactive && !t.gameObject.activeSelf) continue;
                Component? c = t.gameObject.GetComponent(type);
                if (c != null) return c;
            }
            return null;
        }

        public T AddComponent<T>() where T : Component => (T)AddComponent(typeof(T));

        // SendMessage on this object and every descendant.
        public void BroadcastMessage(string methodName, object? value = null)
        {
            ScriptHost.SendMessage(id, methodName, value);
            Transform tr = transform;
            for (int i = 0; i < tr.childCount; i++) tr.GetChild(i).gameObject.BroadcastMessage(methodName, value);
        }

        // SendMessage on this object and every ancestor.
        public void SendMessageUpwards(string methodName, object? value = null)
        {
            for (Transform? t = transform; t != null; t = t.parent) ScriptHost.SendMessage(t.gameObject.id, methodName, value);
        }

        // Calls `methodName` on every script of this object (no parameter, or one matching `value`).
        public void SendMessage(string methodName, object? value = null) => ScriptHost.SendMessage(id, methodName, value);

        public Component AddComponent(Type type)
        {
            if (typeof(MonoBehaviour).IsAssignableFrom(type))
            {
                uint cid;
                fixed (byte* n = Native.Utf8(type.FullName ?? type.Name)) cid = Native.Api.GoAddScript(id, n);
                MonoBehaviour? inst = ScriptHost.FindInstance(cid) ?? ScriptHost.EditModeInstance(cid, id);
                if (inst == null) throw new InvalidOperationException($"Could not create script '{type.FullName}'. Is it a MonoBehaviour defined in Assets/?");
                return inst;
            }
            string? native = Component.NativeTypeName(type);
            if (native == null) throw new ArgumentException($"{type.Name} cannot be added as a component");
            // UI components live on objects that have a RectTransform.
            if (native is "UIImage" or "UIText" or "UIButton" or "UIToggle" or "UISlider" && GetComponent<UI.RectTransform>() is null)
            {
                fixed (byte* rn = Native.Id("RectTransform")) Native.Api.GoAddComponent(id, rn);
            }
            uint comp;
            fixed (byte* n = Native.Id(native)) comp = Native.Api.GoAddComponent(id, n);
            Component added = Component.FromId(comp) ?? throw new InvalidOperationException($"Failed to add {native}");
            if (added is Camera) Camera.InvalidateMainCache();
            Entities.Companions.OnComponentAdded(this, added);
            return added;
        }

        // ---- static helpers --------------------------------------------------------
        public static GameObject? Find(string name)
        {
            fixed (byte* n = Native.Utf8(name)) return FromId(Native.Api.GoFind(n));
        }

        public static GameObject? FindWithTag(string tag)
        {
            byte* sp = stackalloc byte[256];
            if (Native.TryUtf8(tag, new Span<byte>(sp, 256))) return FromId(Native.Api.GoFindWithTag(sp));
            fixed (byte* n = Native.Utf8(tag)) return FromId(Native.Api.GoFindWithTag(n));
        }

        public static GameObject[] FindGameObjectsWithTag(string tag)
        {
            if (Native.Api.BinaryOp != null)
            {
                const int StackCap = 128;
                uint* stackIds = stackalloc uint[StackCap];
                byte* sp = stackalloc byte[256];
                int total;
                if (Native.TryUtf8(tag ?? "", new Span<byte>(sp, 256)))
                    total = Native.Api.BinaryOp(3, sp, null, null, 0, (byte*)stackIds, StackCap * sizeof(uint));
                else
                    fixed (byte* p = Native.Utf8(tag ?? ""))
                        total = Native.Api.BinaryOp(3, p, null, null, 0, (byte*)stackIds, StackCap * sizeof(uint));
                if (total <= 0) return Array.Empty<GameObject>();
                if (total <= StackCap)
                {
                    var arr = new GameObject[total];
                    int k = 0;
                    for (int i = 0; i < total; i++)
                        if (FromId(stackIds[i]) is { } go) arr[k++] = go;
                    return k == total ? arr : arr[..k];
                }
                uint[] rented = ArrayPool<uint>.Shared.Rent(total);
                try
                {
                    int n;
                    fixed (uint* dst = rented)
                    {
                        if (Native.TryUtf8(tag ?? "", new Span<byte>(sp, 256)))
                            n = Math.Min(Native.Api.BinaryOp(3, sp, null, null, 0, (byte*)dst, total * sizeof(uint)), total);
                        else
                            fixed (byte* p = Native.Utf8(tag ?? ""))
                                n = Math.Min(Native.Api.BinaryOp(3, p, null, null, 0, (byte*)dst, total * sizeof(uint)), total);
                    }
                    var arr = new GameObject[n];
                    int k = 0;
                    for (int i = 0; i < n; i++)
                        if (FromId(rented[i]) is { } go) arr[k++] = go;
                    return k == n ? arr : arr[..k];
                }
                finally { ArrayPool<uint>.Shared.Return(rented); }
            }
            string raw = Native.ServiceStringLarge("scene.findByTag", tag ?? "");
            if (string.IsNullOrEmpty(raw)) return Array.Empty<GameObject>();
            var list = new List<GameObject>();
            int start = 0;
            while (start < raw.Length)
            {
                int sp = raw.IndexOf(' ', start);
                ReadOnlySpan<char> tok = sp < 0 ? raw.AsSpan(start) : raw.AsSpan(start, sp - start);
                if (uint.TryParse(tok, out uint gid) && FromId(gid) is { } go)
                    list.Add(go);
                if (sp < 0) break;
                start = sp + 1;
            }
            return list.ToArray();
        }

        public static GameObject CreatePrimitive(PrimitiveType type)
        {
            uint id = Native.Api.GoCreatePrimitive((int)type);
            return FromId(id)!;
        }

        // Snapshot of every object currently in the scene.
        internal static List<GameObject> All()
        {
            int n = Native.Api.SceneObjectCount();
            var list = new List<GameObject>(n);
            for (int i = 0; i < n; i++)
            {
                GameObject? go = FromId(Native.Api.SceneObjectAt(i));
                if (go != null) list.Add(go);
            }
            return list;
        }
    }
}
