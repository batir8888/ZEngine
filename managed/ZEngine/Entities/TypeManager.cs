using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;

namespace ZEngine.Entities
{
    public enum ComponentKind : byte
    {
        Data,       // unmanaged struct in chunk memory
        Tag,        // struct without fields: no memory
        Buffer,     // IBufferElementData: a BufferHeader in the chunk, elements on the heap
        Managed,    // class: an object reference in the chunk's managed arrays
        Shared,     // ISharedComponentData: no memory per entity, the value index is part of the archetype
    }

    internal sealed class ComponentTypeInfo
    {
        public int Index;
        public Type Type = typeof(void);
        public ComponentKind Kind;
        public int SizeInChunk;     // bytes per entity in the chunk (0 for tags and managed components)
        public int ElementSize;     // buffers: bytes per element
        public bool Enableable;     // IEnableableComponent (data, tag or buffer)
        public bool Companion;      // CompanionComponent<T>
        public RawDebugCallback? OnAdded, OnRemoved;   // IDebugOnAdded / IDebugOnRemoved
    }

    // Component types by index. Indices are handed out on first use and stay valid for the process, except that the
    // types of unloaded script assemblies are forgotten on code reload (their indices are not reused).
    public static class TypeManager
    {
        static readonly object s_lock = new();
        static ComponentTypeInfo?[] s_infos = new ComponentTypeInfo?[64];   // [0] = no type
        static int s_count = 1;
        static readonly Dictionary<Type, int> s_byType = new();

        public static int GetTypeIndex<T>() => TypeIndexCache<T>.Index;

        public static int GetTypeIndex(Type type)
        {
            lock (s_lock) return s_byType.TryGetValue(type, out int i) ? i : Register(type);
        }

        public static Type GetType(int typeIndex) => GetInfo(typeIndex).Type;
        public static ComponentKind GetKind(int typeIndex) => GetInfo(typeIndex).Kind;
        public static int GetSizeInChunk(int typeIndex) => GetInfo(typeIndex).SizeInChunk;
        public static bool IsEnableable(int typeIndex) => GetInfo(typeIndex).Enableable;

        internal static ComponentTypeInfo GetInfo(int typeIndex)
        {
            ComponentTypeInfo?[] infos = s_infos;
            return (uint)typeIndex < (uint)infos.Length && infos[typeIndex] is { } info
                ? info
                : throw new ArgumentException($"Unknown component type index {typeIndex}");
        }

        static int Register(Type type)
        {
            var info = new ComponentTypeInfo { Index = s_count, Type = type };
            if (type.IsValueType && typeof(ISharedComponentData).IsAssignableFrom(type))
            {
                info.Kind = ComponentKind.Shared;
            }
            else if (type.IsValueType)
            {
                if (ContainsReferences(type))
                    throw new ArgumentException($"{type.Name}: a component struct may only hold unmanaged data (use a class for managed data)");
                bool buffer = typeof(IBufferElementData).IsAssignableFrom(type);
                int size = RuntimeHelpers.SizeOf(type.TypeHandle);
                if (buffer)
                {
                    info.Kind = ComponentKind.Buffer;
                    info.ElementSize = size;
                    info.SizeInChunk = Unsafe.SizeOf<BufferHeader>();
                }
                else if (type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic).Length == 0)
                {
                    info.Kind = ComponentKind.Tag;
                }
                else
                {
                    info.Kind = ComponentKind.Data;
                    info.SizeInChunk = size;
                    if (size > Chunk.Size / 4) throw new ArgumentException($"{type.Name}: {size} bytes is too large for a component (at most {Chunk.Size / 4})");
                }
            }
            else if (type.IsClass && !type.IsAbstract)
            {
                info.Kind = ComponentKind.Managed;
            }
            else throw new ArgumentException($"{type.Name} cannot be a component (use a struct or a non-abstract class)");
            if (typeof(IEnableableComponent).IsAssignableFrom(type))
            {
                if (info.Kind is ComponentKind.Managed or ComponentKind.Shared)
                    throw new ArgumentException($"{type.Name}: only component structs and buffer elements can be enableable");
                info.Enableable = true;
            }
            info.Companion = type.IsGenericType && type.GetGenericTypeDefinition() == typeof(CompanionComponent<>);
            info.OnAdded = DebugCallbacks.Find(type, info.Kind, typeof(IDebugOnAdded), "OnAdded");
            info.OnRemoved = DebugCallbacks.Find(type, info.Kind, typeof(IDebugOnRemoved), "OnRemoved");

            if (s_count == s_infos.Length)
            {
                var grown = new ComponentTypeInfo?[s_infos.Length * 2];
                Array.Copy(s_infos, grown, s_infos.Length);
                s_infos = grown;
            }
            s_infos[s_count] = info;
            s_byType[type] = s_count;
            return s_count++;
        }

        static bool ContainsReferences(Type type)
        {
            if (type.IsPrimitive || type.IsEnum || type.IsPointer || type.IsFunctionPointer) return false;
            if (!type.IsValueType) return true;
            foreach (FieldInfo f in type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                if (f.FieldType != type && ContainsReferences(f.FieldType)) return true;
            return false;
        }

        // Script assemblies are about to be unloaded: drop their types (indices are not reused, so archetypes that
        // still mention them can never match a new type).
        internal static void OnCodeUnloading()
        {
            lock (s_lock)
            {
                Assembly engine = typeof(TypeManager).Assembly;
                for (int i = 1; i < s_count; i++)
                {
                    ComponentTypeInfo? info = s_infos[i];
                    if (info == null || info.Type.Assembly == engine || !info.Type.Assembly.IsCollectible) continue;
                    s_byType.Remove(info.Type);
                    s_infos[i] = new ComponentTypeInfo { Index = i, Type = typeof(UnloadedComponent), Kind = info.Kind, SizeInChunk = info.SizeInChunk, ElementSize = info.ElementSize, Enableable = info.Enableable, Companion = info.Companion };
                }
            }
        }

        sealed class UnloadedComponent { }
    }

    static class TypeIndexCache<T>
    {
        internal static readonly int Index = TypeManager.GetTypeIndex(typeof(T));
    }
}
