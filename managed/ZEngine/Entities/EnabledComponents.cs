using System;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Threading;

namespace ZEngine.Entities
{
    // A component (data, tag or buffer element) that can be turned off per entity without a structural change: a
    // disabled component stays on the entity, keeps its value, and queries treat the entity as if it lacked it (WithAll
    // and query elements skip it, WithNone matches it). Toggle with SetComponentEnabled on EntityManager,
    // ComponentLookup, ArchetypeChunk, EntityCommandBuffer or an EnabledRefRW<T> query element. New components are
    // enabled.
    public interface IEnableableComponent { }

    // One bit per row of a chunk for each enableable component (rows past the chunk's count are 0).
    internal static unsafe class EnableBit
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static bool Get(ulong* bits, int row) => (bits[row >> 6] & (1UL << row)) != 0;

        public static void Set(ulong* bits, int row, bool on)
        {
            if (on) bits[row >> 6] |= 1UL << row;
            else bits[row >> 6] &= ~(1UL << row);
        }

        // From jobs: rows of one chunk share a word.
        public static void SetAtomic(ulong* bits, int row, bool on)
        {
            ref ulong word = ref bits[row >> 6];
            if (on) Interlocked.Or(ref word, 1UL << row);
            else Interlocked.And(ref word, ~(1UL << row));
        }
    }

    // A row mask of a chunk (chunks hold at most 2048 entities).
    [InlineArray(32)]
    internal struct MaskWords
    {
        ulong m_Word;
    }

    // What a query asks of the enableable components, per entity: enabled (WithAll, query elements), disabled
    // (WithDisabled), absent or disabled (WithNone), any of them enabled (WithAny).
    internal unsafe struct EnabledFilter
    {
        public const byte Enabled = 0, Disabled = 1, None = 2, AnyEnableable = 3, AnyOther = 4;
        const int Max = 16;

        fixed int m_Types[Max];
        fixed byte m_Modes[Max];
        int m_Count;

        public readonly bool Active => m_Count > 0;

        public void Add(int typeIndex, byte mode)
        {
            if (m_Count == Max) throw new InvalidOperationException($"A query can filter at most {Max} enableable components");
            m_Types[m_Count] = typeIndex;
            m_Modes[m_Count++] = mode;
        }

        // The rows of the chunk that pass: 0 none, 1 all, 2 those set in `mask` (one bit per row).
        public int Compute(Chunk* c, ulong* mask)
        {
            int n = c->Count;
            if (n == 0) return 0;
            int words = (n + 63) >> 6;
            for (int w = 0; w < words; w++) mask[w] = ~0UL;
            if ((n & 63) != 0) mask[words - 1] = (1UL << n) - 1;
            ArchetypeData* d = c->Archetype;
            ulong* any = stackalloc ulong[words];
            bool anyClause = false, anyMet = false, anyBits = false;
            for (int k = 0; k < m_Count; k++)
            {
                int i = d->IndexOf(m_Types[k]);
                byte mode = m_Modes[k];
                if (mode is AnyOther or AnyEnableable) anyClause = true;
                if (mode == AnyOther) anyMet |= i >= 0;
                if (i < 0 || mode == AnyOther) continue;
                ulong* bits = (ulong*)((byte*)c + d->EnableOffsets[i]);
                if (mode == Enabled)
                {
                    for (int w = 0; w < words; w++) mask[w] &= bits[w];
                }
                else if (mode is Disabled or None)
                {
                    for (int w = 0; w < words; w++) mask[w] &= ~bits[w];
                }
                else
                {
                    if (!anyBits) for (int w = 0; w < words; w++) any[w] = 0;
                    anyBits = true;
                    for (int w = 0; w < words; w++) any[w] |= bits[w];
                }
            }
            if (anyClause && !anyMet)
            {
                if (!anyBits) return 0;
                for (int w = 0; w < words; w++) mask[w] &= any[w];
            }
            int passing = 0;
            for (int w = 0; w < words; w++) passing += BitOperations.PopCount(mask[w]);
            return passing == 0 ? 0 : passing == n ? 1 : 2;
        }

        public bool Passes(Chunk* c, int row)
        {
            ulong* mask = stackalloc ulong[32];
            int r = Compute(c, mask);
            return r == 1 || (r == 2 && EnableBit.Get(mask, row));
        }

        public static int Count(ulong* mask, int rows)
        {
            int n = 0;
            for (int w = 0; w < (rows + 63) >> 6; w++) n += BitOperations.PopCount(mask[w]);
            return n;
        }
    }

    // The rows of a chunk that an IJobChunk's query matches (with enableable components some rows of a chunk may not):
    // while (e.NextEntityIndex(out int i)) { ... }.
    public unsafe struct ChunkEntityEnumerator
    {
        readonly ulong* m_Mask;
        readonly int m_Count;
        int m_Index;

        public ChunkEntityEnumerator(in ArchetypeChunk chunk)
        {
            m_Mask = chunk.m_Mask;
            m_Count = chunk.Count;
            m_Index = -1;
        }

        public bool NextEntityIndex(out int index)
        {
            while (++m_Index < m_Count)
            {
                if (m_Mask == null || EnableBit.Get(m_Mask, m_Index))
                {
                    index = m_Index;
                    return true;
                }
            }
            index = m_Count;
            return false;
        }
    }

    // Query elements for the enabled state of a component: the query matches the entities that have it, enabled or
    // not (as WithPresent).
    public readonly unsafe struct EnabledRefRW<T> : IQueryElement where T : unmanaged, IEnableableComponent
    {
        readonly ulong* m_Bits;
        readonly int m_Index;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.EnabledReadWrite;

        public bool ValueRO => EnableBit.Get(m_Bits, m_Index);
        public bool ValueRW
        {
            get => EnableBit.Get(m_Bits, m_Index);
            set => EnableBit.SetAtomic(m_Bits, m_Index, value);
        }
    }

    public readonly unsafe struct EnabledRefRO<T> : IQueryElement where T : unmanaged, IEnableableComponent
    {
        readonly ulong* m_Bits;
        readonly int m_Index;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.EnabledReadOnly;

        public bool ValueRO => EnableBit.Get(m_Bits, m_Index);
    }

    // The layout of EnabledRefRW/RO, made by QueryElement.
    internal unsafe struct EnabledRaw
    {
        public byte* Bits;
        public int Index;
    }

    public sealed unsafe partial class EntityManager
    {
        public bool IsComponentEnabled<T>(Entity entity) => IsComponentEnabled(entity, TypeManager.GetTypeIndex<T>());
        public bool IsComponentEnabled(Entity entity, ComponentType type) => IsComponentEnabled(entity, type.TypeIndex);
        public void SetComponentEnabled<T>(Entity entity, bool value) => SetComponentEnabled(entity, TypeManager.GetTypeIndex<T>(), value);
        public void SetComponentEnabled(Entity entity, ComponentType type, bool value) => SetComponentEnabled(entity, type.TypeIndex, value);

        bool IsComponentEnabled(Entity entity, int typeIndex)
        {
            EntityInChunk* loc = Locate(entity);
            int i = EnableIndex(loc, entity, typeIndex);
            m_Deps.CompleteRead(typeIndex);
            return EnableBit.Get(Chunk.EnableBits(loc->Chunk, i), loc->IndexInChunk);
        }

        // Not a structural change: the jobs that use the component are completed and its change version moves.
        internal void SetComponentEnabled(Entity entity, int typeIndex, bool value)
        {
            EntityInChunk* loc = Locate(entity);
            int i = EnableIndex(loc, entity, typeIndex);
            m_Deps.CompleteWrite(typeIndex);
            Chunk.ChangeVersions(loc->Chunk)[i] = m_Store->GlobalSystemVersion;
            EnableBit.Set(Chunk.EnableBits(loc->Chunk, i), loc->IndexInChunk, value);
        }

        static int EnableIndex(EntityInChunk* loc, Entity entity, int typeIndex)
        {
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            if (i < 0) throw new ArgumentException($"{entity} has no {TypeManager.GetType(typeIndex).Name}");
            if (d->EnableOffsets[i] == 0) throw new ArgumentException($"{TypeManager.GetType(typeIndex).Name} is not an IEnableableComponent");
            return i;
        }
    }
}
