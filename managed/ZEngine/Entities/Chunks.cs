using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace ZEngine.Entities
{
    // A DynamicBuffer as stored in a chunk: the elements live in their own heap block.
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct BufferHeader
    {
        public byte* Pointer;
        public int Length;
        public int Capacity;
    }

    // The layout of an archetype's chunks, in native memory so that jobs can address components without the managed
    // Archetype object. Arrays have TypeCount entries, in type index order.
    internal unsafe struct ArchetypeData
    {
        public int TypeCount;
        public int Capacity;        // entities per chunk
        public int EntityOffset;    // offset of the Entity column from the chunk start
        public int ManagedCount;
        public int EnableableCount;
        public int* Types;
        public int* Offsets;        // column offset from the chunk start (0 for tags and managed components)
        public int* Sizes;          // bytes per entity (0 for tags and managed components)
        public int* ManagedSlots;   // index into the chunk's managed arrays (-1 for unmanaged types)
        public int* SharedValues;   // shared components: the value index in the world's store (-1 for other types)
        public int* EnableOffsets;  // enableable components: offset of the enabled bits (one per row) from the chunk start, else 0
        public byte* Kinds;         // ComponentKind
        public nint Store;          // GCHandle of the world's SharedComponentStore

        // Position of a type in the arrays, -1 when the archetype does not have it (types are sorted: binary search).
        public int IndexOf(int typeIndex)
        {
            int lo = 0, hi = TypeCount - 1;
            while (lo <= hi)
            {
                int mid = (lo + hi) >> 1;
                int t = Types[mid];
                if (t == typeIndex) return mid;
                if (t < typeIndex) lo = mid + 1;
                else hi = mid - 1;
            }
            return -1;
        }
    }

    // Header of a 16 KiB chunk: entities of one archetype as structure-of-arrays. The per-type change versions follow
    // the header, then the Entity column and one column per component with memory.
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct Chunk
    {
        public const int Size = 16 * 1024;
        public const int HeaderSize = 64;

        public ArchetypeData* Archetype;
        public int Count;
        public int Capacity;
        public int ListIndex;       // position in Archetype.Chunks
        public int NotFullIndex;    // position in Archetype.NotFull, -1 when full
        public int ManagedIndex;    // the chunk's managed arrays in the world's ManagedStore, -1 without managed types
        public int ArchetypeIndex;  // World archetype list position (Archetype.Index)

        public static uint* ChangeVersions(Chunk* c) => (uint*)((byte*)c + HeaderSize);
        public static Entity* Entities(Chunk* c) => (Entity*)((byte*)c + c->Archetype->EntityOffset);
        public static byte* Column(Chunk* c, int indexInArchetype) => (byte*)c + c->Archetype->Offsets[indexInArchetype];
        public static ulong* EnableBits(Chunk* c, int indexInArchetype) => (ulong*)((byte*)c + c->Archetype->EnableOffsets[indexInArchetype]);
    }

    internal static unsafe class ChunkMemory
    {
        static int Align16(int v) => (v + 15) & ~15;

        // Fills in the layout of an archetype with the given sorted types.
        internal static ArchetypeData* CreateLayout(int[] types, int[] shared, nint store)
        {
            int n = types.Length;
            var data = (ArchetypeData*)NativeMemory.AllocZeroed((nuint)sizeof(ArchetypeData));
            data->TypeCount = n;
            data->Types = (int*)NativeMemory.Alloc((nuint)Math.Max(1, n * 6 * sizeof(int)));
            data->Offsets = data->Types + n;
            data->Sizes = data->Offsets + n;
            data->ManagedSlots = data->Sizes + n;
            data->SharedValues = data->ManagedSlots + n;
            data->EnableOffsets = data->SharedValues + n;
            data->Store = store;
            data->Kinds = (byte*)NativeMemory.AllocZeroed((nuint)Math.Max(1, n));
            int perEntity = sizeof(Entity), columns = 1, managed = 0, enableable = 0;
            for (int i = 0; i < n; i++)
            {
                ComponentTypeInfo info = TypeManager.GetInfo(types[i]);
                data->Types[i] = types[i];
                data->Sizes[i] = info.SizeInChunk;
                data->Kinds[i] = (byte)info.Kind;
                data->ManagedSlots[i] = info.Kind == ComponentKind.Managed ? managed++ : -1;
                data->SharedValues[i] = shared[i];
                data->EnableOffsets[i] = 0;
                if (info.Enableable) enableable++;
                perEntity += info.SizeInChunk;
                if (info.SizeInChunk > 0) columns++;
            }
            data->ManagedCount = managed;
            data->EnableableCount = enableable;
            int start = Align16(Chunk.HeaderSize + n * sizeof(uint));
            // Enableable components take a bit per entity (a row mask holds at most 2048 rows).
            int capacity = Math.Max(1, Math.Min(2048, (Chunk.Size - start - 16 * (columns + enableable)) * 8 / (perEntity * 8 + enableable)));
            while (true)
            {
                int at = start;
                data->EntityOffset = at;
                at = Align16(at + capacity * sizeof(Entity));
                for (int i = 0; i < n; i++)
                {
                    int size = data->Sizes[i];
                    data->Offsets[i] = size > 0 ? at : 0;
                    if (size > 0) at = Align16(at + capacity * size);
                }
                for (int i = 0; i < n; i++)
                {
                    if (!TypeManager.GetInfo(types[i]).Enableable) continue;
                    data->EnableOffsets[i] = at;
                    at = Align16(at + (capacity + 63) / 64 * sizeof(ulong));
                }
                if (at <= Chunk.Size) break;
                if (capacity == 1)
                {
                    FreeLayout(data);
                    throw new ArgumentException("The archetype cannot fit even one entity in a 16 KiB chunk");
                }
                capacity--;
            }
            data->Capacity = capacity;
            return data;
        }

        internal static void FreeLayout(ArchetypeData* data)
        {
            NativeMemory.Free(data->Types);
            NativeMemory.Free(data->Kinds);
            NativeMemory.Free(data);
        }

        internal static Chunk* Allocate() => (Chunk*)NativeMemory.AlignedAlloc(Chunk.Size, 64);
        internal static void Free(Chunk* c) => NativeMemory.AlignedFree(c);
    }

    // The entities that have exactly one set of component types and, for the shared components among them, one set of
    // values: archetypes that differ only in shared values are siblings with the same Base.
    internal sealed unsafe class Archetype
    {
        public readonly int Index;
        public readonly int[] Types;    // sorted type indices
        public readonly int[] Shared;   // per type: the shared value index (-1 for other types)
        public readonly bool HasShared;
        public Archetype Base;          // the sibling with default shared values (this one without shared components)
        public readonly ArchetypeData* Data;
        public readonly List<nint> Chunks = new();
        public readonly List<nint> NotFull = new();
        public readonly bool Disabled, Prefab;
        public readonly bool HasBuffers, HasManaged;
        public readonly bool HasDebugCallbacks;    // a type with IDebugOnAdded / IDebugOnRemoved
        public int EntityCount;
        public readonly Dictionary<int, Archetype> AddEdges = new(), RemoveEdges = new();
        public readonly Dictionary<long, Archetype> SharedEdges = new();   // (type << 32 | value) -> sibling

        public Archetype(int index, int[] types, int[] shared, nint store)
        {
            Index = index;
            Types = types;
            Shared = shared;
            Base = this;
            foreach (int v in shared)
                if (v >= 0) HasShared = true;
            Data = ChunkMemory.CreateLayout(types, shared, store);
            int disabled = TypeManager.GetTypeIndex<Disabled>(), prefab = TypeManager.GetTypeIndex<Prefab>();
            foreach (int t in types)
            {
                if (t == disabled) Disabled = true;
                if (t == prefab) Prefab = true;
                ComponentKind k = TypeManager.GetKind(t);
                if (k == ComponentKind.Buffer) HasBuffers = true;
                if (k == ComponentKind.Managed) HasManaged = true;
                if (TypeManager.GetInfo(t) is { OnAdded: not null } or { OnRemoved: not null }) HasDebugCallbacks = true;
            }
        }

        public int ChunkCount => Chunks.Count;
        public Chunk* ChunkAt(int i) => (Chunk*)Chunks[i];

        public bool Has(int typeIndex) => Array.BinarySearch(Types, typeIndex) >= 0;

        // The value index of a shared component (-1 when the archetype does not have it).
        public int SharedValueOf(int typeIndex)
        {
            int i = Array.BinarySearch(Types, typeIndex);
            return i >= 0 ? Shared[i] : -1;
        }

        public override string ToString()
        {
            var names = new string[Types.Length];
            for (int i = 0; i < names.Length; i++) names[i] = TypeManager.GetType(Types[i]).Name;
            return $"Archetype({string.Join(", ", names)})";
        }
    }
}
