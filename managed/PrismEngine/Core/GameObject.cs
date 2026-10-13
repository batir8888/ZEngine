using System;
using System.Collections.Generic;
using PrismEngine.Interop;

namespace PrismEngine
{
    public sealed unsafe class GameObject : Object
    {
        static readonly Dictionary<uint, GameObject> s_cache = new();
        Transform? _transform;

        GameObject(uint id) { this.id = id; }

        public GameObject() : this("GameObject") { }

        public GameObject(string name)
        {
            fixed (byte* n = Native.Utf8(name)) id = Native.Api.GoCreate(n, 0);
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
            if (s_cache.Count > 20000) Prune();
            s_cache[id] = go;
            return go;
        }

        static void Prune()
        {
            var dead = new List<uint>();
            foreach (var kv in s_cache) if (!kv.Value.Exists) dead.Add(kv.Key);
            foreach (uint k in dead) s_cache.Remove(k);
        }

        internal static void ClearCache() => s_cache.Clear();

        internal override bool Exists => Native.Api.GoExists(id) != 0;

        public override string name
        {
            get => Native.Read(Native.Api.GoGetName, id);
            set { fixed (byte* p = Native.Utf8(value)) Native.Api.GoSetName(id, p); }
        }

        public string tag
        {
            get => Native.Read(Native.Api.GoGetTag, id);
            set { fixed (byte* p = Native.Utf8(value)) Native.Api.GoSetTag(id, p); }
        }

        public int layer
        {
            get => Native.Api.GoGetLayer(id);
            set => Native.Api.GoSetLayer(id, value);
        }

        public bool activeSelf => Native.Api.GoGetActiveSelf(id) != 0;
        public bool activeInHierarchy => Native.Api.GoGetActiveInHierarchy(id) != 0;
        public void SetActive(bool value) => Native.Api.GoSetActive(id, value ? 1 : 0);
        public bool CompareTag(string t) => tag == t;

        public Transform transform
        {
            get
            {
                if (_transform == null || !_transform.Exists)
                    _transform = (Transform?)Component.FromId(Native.Api.GoComponentAt(id, 0))!;
                return _transform;
            }
        }

        public GameObject gameObject => this;

        // ---- components ----------------------------------------------------------
        public T? GetComponent<T>() where T : Component
        {
            if (typeof(T) == typeof(Transform)) return (T)(object)transform;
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
            int n = Native.Api.GoComponentCount(id);
            for (int i = 0; i < n; i++)
                if (Component.FromId(Native.Api.GoComponentAt(id, i)) is T t) list.Add(t);
            return list.ToArray();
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

        public T AddComponent<T>() where T : Component => (T)AddComponent(typeof(T));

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
            return Component.FromId(comp) ?? throw new InvalidOperationException($"Failed to add {native}");
        }

        // ---- static helpers --------------------------------------------------------
        public static GameObject? Find(string name)
        {
            fixed (byte* n = Native.Utf8(name)) return FromId(Native.Api.GoFind(n));
        }

        public static GameObject? FindWithTag(string tag)
        {
            fixed (byte* n = Native.Utf8(tag)) return FromId(Native.Api.GoFindWithTag(n));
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
