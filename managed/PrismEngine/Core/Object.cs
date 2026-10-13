using System;
using System.Collections.Generic;
using PrismEngine.Interop;

namespace PrismEngine
{
    public enum Space { World = 0, Self = 1 }
    public enum PrimitiveType { Cube = 0, Sphere = 1, Capsule = 2, Cylinder = 3, Plane = 4, Quad = 5 }

    // Base class for everything that lives in a scene. Mirrors the familiar "destroyed objects compare equal to null" rule.
    public abstract unsafe class Object
    {
        internal uint id;
        internal abstract bool Exists { get; }

        public abstract string name { get; set; }
        public int GetInstanceID() => (int)id;

        public static bool operator ==(Object? a, Object? b)
        {
            bool an = ReferenceEquals(a, null) || !a.Exists;
            bool bn = ReferenceEquals(b, null) || !b.Exists;
            if (an && bn) return true;
            if (an || bn) return false;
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
            if (obj is GameObject go) Native.Api.GoDestroy(go.id);
            else if (obj is Component c) c.DestroyComponent();
        }
        public static void Destroy(Object? obj, float delay)
        {
            if (delay <= 0f) { Destroy(obj); return; }
            ScriptHost.ScheduleDestroy(obj, delay);
        }
        public static void DestroyImmediate(Object? obj) => Destroy(obj);

        public static GameObject? Instantiate(GameObject original) => Instantiate(original, null);

        public static GameObject? Instantiate(GameObject original, Transform? parent)
        {
            if (ReferenceEquals(original, null) || !original.Exists) return null;
            uint cloneId = Native.Api.GoInstantiate(original.id, parent != null ? parent.goId : 0);
            return GameObject.FromId(cloneId);
        }

        public static GameObject? Instantiate(GameObject original, Vector3 position, Quaternion rotation, Transform? parent = null)
        {
            GameObject? clone = Instantiate(original, parent);
            if (clone != null)
            {
                clone.transform.position = position;
                clone.transform.rotation = rotation;
            }
            return clone;
        }

        public static T? FindFirstObjectByType<T>() where T : Component
        {
            foreach (GameObject go in GameObject.All())
            {
                T? c = go.GetComponent<T>();
                if (c != null) return c;
            }
            return null;
        }

        public static T[] FindObjectsByType<T>() where T : Component
        {
            var list = new List<T>();
            foreach (GameObject go in GameObject.All()) list.AddRange(go.GetComponents<T>());
            return list.ToArray();
        }
    }
}
