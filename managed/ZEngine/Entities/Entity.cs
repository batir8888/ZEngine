using System;

namespace ZEngine.Entities
{
    // A handle to an entity of a world: the slot index and the version of the slot's current occupant. The null entity
    // (default) has version 0; live entities start at version 1, so a handle to a destroyed entity never comes back to life.
    public struct Entity : IEquatable<Entity>, IComparable<Entity>
    {
        public int Index;
        public int Version;

        public static Entity Null => default;

        public static bool operator ==(Entity a, Entity b) => a.Index == b.Index && a.Version == b.Version;
        public static bool operator !=(Entity a, Entity b) => !(a == b);
        public bool Equals(Entity other) => this == other;
        public override bool Equals(object? obj) => obj is Entity e && this == e;
        public override int GetHashCode() => Index * 397 ^ Version;
        public int CompareTo(Entity other) => Index != other.Index ? Index.CompareTo(other.Index) : Version.CompareTo(other.Version);
        public override string ToString() => this == Null ? "Entity.Null" : $"Entity({Index}:{Version})";
    }

    // Component data. A struct of unmanaged fields lives in chunk memory (a struct without fields is a tag: it takes no
    // memory, only marks the entity). A class is a managed component, stored as an object reference; every
    // MonoBehaviour that implements IComponentData is one, on the entity of its GameObject.
    public interface IComponentData { }

    // An element of a DynamicBuffer<T>: a resizable array per entity.
    public interface IBufferElementData { }

    // A value shared by many entities (a struct; it may hold references, such as a Mesh and a Material). Entities with
    // equal values share chunks: the value is a property of the chunk, not stored per entity. Changing it moves the
    // entity to another chunk; queries can filter by it (SetSharedComponentFilter, WithSharedComponentFilter).
    // Values are compared with EqualityComparer<T>.Default (implement IEquatable<T> for speed) and kept while the
    // world lives.
    public interface ISharedComponentData { }

    // Entities with this tag are skipped by queries unless they ask for it (EntityQueryOptions.IncludeDisabled).
    // GameObject entities get it while their GameObject is inactive in the hierarchy.
    public struct Disabled : IComponentData { }

    // Marks entities to instantiate from: skipped by queries unless EntityQueryOptions.IncludePrefab; Instantiate
    // removes it from the copies.
    public struct Prefab : IComponentData { }

    // A component type as used by queries and archetypes: the type index plus how the user accesses it.
    public struct ComponentType : IEquatable<ComponentType>
    {
        public enum AccessMode { ReadWrite, ReadOnly, Exclude }

        public int TypeIndex;
        public AccessMode AccessModeType;

        public ComponentType(Type type, AccessMode accessMode = AccessMode.ReadWrite)
        {
            TypeIndex = TypeManager.GetTypeIndex(type);
            AccessModeType = accessMode;
        }

        public static ComponentType ReadWrite<T>() => new ComponentType { TypeIndex = TypeManager.GetTypeIndex<T>() };
        public static ComponentType ReadOnly<T>() => new ComponentType { TypeIndex = TypeManager.GetTypeIndex<T>(), AccessModeType = AccessMode.ReadOnly };
        public static ComponentType Exclude<T>() => new ComponentType { TypeIndex = TypeManager.GetTypeIndex<T>(), AccessModeType = AccessMode.Exclude };
        public static ComponentType ReadWrite(Type type) => new ComponentType(type);
        public static ComponentType ReadOnly(Type type) => new ComponentType(type, AccessMode.ReadOnly);
        public static ComponentType Exclude(Type type) => new ComponentType(type, AccessMode.Exclude);

        public static implicit operator ComponentType(Type type) => new ComponentType(type);

        public Type GetManagedType() => TypeManager.GetType(TypeIndex);
        public bool IsBuffer => TypeManager.GetInfo(TypeIndex).Kind == ComponentKind.Buffer;
        public bool IsManagedComponent => TypeManager.GetInfo(TypeIndex).Kind == ComponentKind.Managed;
        public bool IsSharedComponent => TypeManager.GetInfo(TypeIndex).Kind == ComponentKind.Shared;
        public bool IsZeroSized => TypeManager.GetInfo(TypeIndex).SizeInChunk == 0;
        public bool IsEnableable => TypeManager.GetInfo(TypeIndex).Enableable;

        public static bool operator ==(ComponentType a, ComponentType b) => a.TypeIndex == b.TypeIndex && a.AccessModeType == b.AccessModeType;
        public static bool operator !=(ComponentType a, ComponentType b) => !(a == b);
        public bool Equals(ComponentType other) => this == other;
        public override bool Equals(object? obj) => obj is ComponentType c && this == c;
        public override int GetHashCode() => TypeIndex * 5813 + (int)AccessModeType;
        public override string ToString() => AccessModeType == AccessMode.ReadWrite
            ? TypeManager.GetType(TypeIndex).Name
            : $"{AccessModeType}({TypeManager.GetType(TypeIndex).Name})";
    }
}
