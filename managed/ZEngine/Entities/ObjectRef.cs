using System;
using System.Collections.Generic;

namespace ZEngine.Entities
{
    // A reference to an Object (an asset, a GameObject, a component) that unmanaged data can hold: component structs,
    // jobs, native collections. It stores the object's EntityId; Value finds the object (main thread). Asset objects
    // and ScriptableObjects referenced this way stay alive until Play ends; scene objects are found while they exist.
    public struct ObjectRef<T> : IEquatable<ObjectRef<T>> where T : Object
    {
        public EntityId Id;

        public ObjectRef(T? value) { Id = ObjectRefs.Retain(value); }

        public T? Value
        {
            readonly get => Object.FromEntityId(Id) as T ?? ObjectRefs.Retained(Id) as T;
            set => Id = ObjectRefs.Retain(value);
        }

        public readonly bool IsValid() => Value != null;

        public static implicit operator ObjectRef<T>(T? value) => new(value);
        public static implicit operator T?(ObjectRef<T> reference) => reference.Value;

        public static bool operator ==(ObjectRef<T> a, ObjectRef<T> b) => a.Id == b.Id;
        public static bool operator !=(ObjectRef<T> a, ObjectRef<T> b) => a.Id != b.Id;
        public readonly bool Equals(ObjectRef<T> other) => Id == other.Id;
        public override readonly bool Equals(object? obj) => obj is ObjectRef<T> r && Id == r.Id;
        public override readonly int GetHashCode() => Id.GetHashCode();
        public override readonly string ToString() => Value is { } v ? $"ObjectRef({v.name})" : "ObjectRef(null)";
    }

    // Managed objects (assets, ScriptableObjects) held by ObjectRefs: the id alone would not keep them alive.
    internal static class ObjectRefs
    {
        static readonly Dictionary<EntityId, Object> s_retained = new();

        internal static EntityId Retain(Object? o)
        {
            if (ReferenceEquals(o, null)) return default;
            EntityId id = o.GetEntityId();
            if (o is not GameObject and not Component) lock (s_retained) s_retained[id] = o;
            return id;
        }

        internal static Object? Retained(EntityId id)
        {
            lock (s_retained) return s_retained.TryGetValue(id, out Object? o) && o ? o : null;
        }

        // Play ended (the worlds that held the references are gone) or code is reloading.
        internal static void Clear()
        {
            lock (s_retained) s_retained.Clear();
        }
    }

    // A component of a GameObject entity that has no ECS equivalent (Light, Camera, MeshRenderer, colliders...), as an
    // unmanaged component: queries can ask for it (WithAll<CompanionComponent<Light>>()) and it can be read from
    // systems and jobs; the component itself is used on the main thread (Value, EntityManager.GetCompanion). A
    // GameObject's entity gets one per engine component of the GameObject (Transform aside), kept up to date as
    // components are added and destroyed through scripts.
    public struct CompanionComponent<T> : IComponentData where T : Component
    {
        public ObjectRef<T> Reference;

        public CompanionComponent(T? component) { Reference = component; }

        public readonly T? Value => Reference.Value;
    }

    public sealed unsafe partial class EntityManager
    {
        // A component of the entity's GameObject: the CompanionComponent<T> of the entity, else, for a GameObject
        // entity, the GameObject's component of that type (MonoBehaviours too).
        public T GetCompanion<T>(Entity entity) where T : Component
            => TryGetCompanion<T>(entity, out T? c) ? c : throw new ArgumentException($"{entity} has no companion {typeof(T).Name}");

        public bool TryGetCompanion<T>(Entity entity, out T component) where T : Component
        {
            component = null!;
            if (!Exists(entity)) return false;
            if (HasComponent<CompanionComponent<T>>(entity) && GetComponentData<CompanionComponent<T>>(entity).Value is { } c)
            {
                component = c;
                return true;
            }
            if (GetObjectOrNull(entity, TypeManager.GetTypeIndex<GameObject>()) is GameObject go && go && go.GetComponent<T>() is { } found)
            {
                component = found;
                return true;
            }
            return false;
        }
    }
}
