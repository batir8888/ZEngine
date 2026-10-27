using System;
using System.Collections.Generic;
using System.Text;
using ZEngine.Entities;
using ZEngine.Interop;
using ZEngine.Transforms;

namespace ZEngine.Rendering
{
    // How an entity is drawn: a mesh and a material (asset references as in MeshRenderer: "builtin:<Name>" or an asset
    // GUID; an empty material is the default one). A shared component: entities with equal values are drawn together,
    // with GPU instancing, at their LocalToWorld. Entities without LocalToWorld, Disabled ones and prefabs are not drawn.
    public struct RenderMesh : ISharedComponentData, IEquatable<RenderMesh>
    {
        public string mesh = "";
        public string material = "";
        public int layer;
        public bool castShadows = true;
        public bool receiveShadows = true;

        public RenderMesh() { }

        public RenderMesh(string mesh, string material)
        {
            this.mesh = mesh;
            this.material = material;
        }

        public bool Equals(RenderMesh other) => mesh == other.mesh && material == other.material && layer == other.layer
                                                && castShadows == other.castShadows && receiveShadows == other.receiveShadows;
        public override bool Equals(object? obj) => obj is RenderMesh r && Equals(r);
        public override int GetHashCode() => HashCode.Combine(mesh, material, layer, castShadows, receiveShadows);
    }

    public static class RenderMeshUtility
    {
        // Makes the entity drawn: RenderMesh and, when it has none, LocalToWorld (identity until a transform system
        // writes it; give the entity a LocalTransform to place it).
        public static void AddComponents(Entity entity, EntityManager entityManager, RenderMesh renderMesh)
        {
            entityManager.AddSharedComponent(entity, renderMesh);
            if (!entityManager.HasComponent<LocalToWorld>(entity))
                entityManager.AddComponentData(entity, new LocalToWorld { Value = float4x4.identity });
        }
    }

    // Hands the entities with RenderMesh and LocalToWorld to the renderer: one batch per RenderMesh value with the
    // instances' world matrices. Runs at the end of the frame's simulation; when no chunk was changed or moved since
    // the last run the renderer keeps the previous batches.
    [UpdateInGroup(typeof(PresentationSystemGroup))]
    public sealed unsafe partial class EntitiesGraphicsSystem : SystemBase
    {
        EntityQuery m_Query = null!;
        int m_Structural = -1;
        bool m_Submitted, m_Drawn;
        readonly Dictionary<int, int> m_BatchOf = new();     // shared value index -> batch
        readonly List<int> m_Values = new();                 // batch -> shared value index
        int[] m_Counts = new int[16];
        int[] m_Infos = new int[64];
        float4x4[] m_Matrices = new float4x4[1024];
        byte[] m_Refs = new byte[1024];

        protected override void OnCreate()
        {
            m_Query = GetEntityQuery(ComponentType.ReadOnly<RenderMesh>(), ComponentType.ReadOnly<LocalToWorld>());
        }

        protected override void OnDestroy()
        {
            if (m_Drawn) Submit(0, 0, 0);
        }

        protected override void OnUpdate()
        {
            EntityManager m = EntityManager;
            int l2w = TypeManager.GetTypeIndex<LocalToWorld>();
            uint since = LastSystemVersion;
            // The transform jobs mark LocalToWorld as changed when they run: wait for them before looking.
            m_Query.CompleteDependency();
            bool changed = !m_Submitted || m.StructuralVersion != m_Structural;
            ChunkIterator it = m_Query.Chunks();
            while (!changed && it.Next(out Chunk* c))
                changed = ChangeFilter.DidChange(Chunk.ChangeVersions(c)[c->Archetype->IndexOf(l2w)], since);
            if (!changed) return;

            // Batches by RenderMesh value, then the instances of each batch side by side.
            int shared = TypeManager.GetTypeIndex<RenderMesh>();
            m_BatchOf.Clear();
            m_Values.Clear();
            int total = 0;
            it = m_Query.Chunks();
            while (it.Next(out Chunk* c))
            {
                int value = c->Archetype->SharedValues[c->Archetype->IndexOf(shared)];
                if (!m_BatchOf.TryGetValue(value, out int b))
                {
                    m_BatchOf[value] = b = m_Values.Count;
                    m_Values.Add(value);
                    if (m_Counts.Length < m_Values.Count) Array.Resize(ref m_Counts, m_Values.Count * 2);
                    m_Counts[b] = 0;
                }
                m_Counts[b] += c->Count;
                total += c->Count;
            }
            if (m_Matrices.Length < total) m_Matrices = new float4x4[Math.Max(total, m_Matrices.Length * 2)];
            if (m_Infos.Length < m_Values.Count * 4) m_Infos = new int[m_Values.Count * 8];
            Span<int> at = m_Values.Count <= 256 ? stackalloc int[m_Values.Count] : new int[m_Values.Count];
            for (int b = 0, start = 0; b < m_Values.Count; b++)
            {
                at[b] = start;
                start += m_Counts[b];
            }
            fixed (float4x4* dst = m_Matrices)
            {
                it = m_Query.Chunks();
                while (it.Next(out Chunk* c))
                {
                    ArchetypeData* d = c->Archetype;
                    int b = m_BatchOf[d->SharedValues[d->IndexOf(shared)]];
                    long bytes = (long)c->Count * sizeof(float4x4);
                    Buffer.MemoryCopy(Chunk.Column(c, d->IndexOf(l2w)), dst + at[b], bytes, bytes);
                    at[b] += c->Count;
                }
            }

            // Asset references and settings per batch.
            List<RenderMesh> values = m.m_Shared.Of<RenderMesh>().Values;
            int bytesUsed = 0;
            for (int b = 0; b < m_Values.Count; b++)
            {
                RenderMesh r = values[m_Values[b]];
                AppendRef(ref bytesUsed, r.mesh);
                AppendRef(ref bytesUsed, r.material);
                m_Infos[b * 4] = m_Counts[b];
                m_Infos[b * 4 + 1] = r.layer;
                m_Infos[b * 4 + 2] = (r.castShadows ? 1 : 0) | (r.receiveShadows ? 2 : 0);
                m_Infos[b * 4 + 3] = 0;
            }
            Submit(m_Values.Count, total, bytesUsed);
            m_Submitted = true;
            m_Structural = m.StructuralVersion;
        }

        void AppendRef(ref int used, string? text)
        {
            text ??= "";
            int need = used + Encoding.UTF8.GetMaxByteCount(text.Length) + 1;
            if (m_Refs.Length < need) Array.Resize(ref m_Refs, Math.Max(need, m_Refs.Length * 2));
            used += Encoding.UTF8.GetBytes(text, 0, text.Length, m_Refs, used);
            m_Refs[used++] = 0;
        }

        void Submit(int batches, int instances, int refBytes)
        {
            if (Native.Api.RenderInstances == null) return;
            if (refBytes == 0) m_Refs[0] = 0;
            fixed (byte* refs = m_Refs)
            fixed (int* infos = m_Infos)
            fixed (float4x4* matrices = m_Matrices)
                Native.Api.RenderInstances(refs, infos, batches, (float*)matrices);
            m_Drawn = batches > 0;
        }
    }
}
