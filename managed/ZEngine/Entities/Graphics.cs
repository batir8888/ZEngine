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
    // the last run the renderer keeps the previous batches, and without structural changes it gets only the matrices
    // of the chunks whose LocalToWorld changed.
    [UpdateInGroup(typeof(PresentationSystemGroup))]
    public sealed unsafe partial class EntitiesGraphicsSystem : SystemBase
    {
        EntityQuery _query = null!;
        int _structural = -1;
        bool _submitted, _drawn;
        readonly Dictionary<int, int> _batchOf = new();     // shared value index -> batch
        readonly List<int> _values = new();                 // batch -> shared value index
        int[] _counts = new int[16];
        int[] _offsets = new int[16];
        int[] _infos = new int[64];
        float4x4[] _matrices = new float4x4[1024];
        byte[] _refs = new byte[1024];
        int[] _ranges = new int[48];

        protected override void OnCreate()
        {
            _query = GetEntityQuery(ComponentType.ReadOnly<RenderMesh>(), ComponentType.ReadOnly<LocalToWorld>());
        }

        protected override void OnDestroy()
        {
            if (_drawn) Submit(0, 0, 0);
        }

        protected override void OnUpdate()
        {
            EntityManager m = EntityManager;
            int l2w = TypeManager.GetTypeIndex<LocalToWorld>();
            uint since = LastSystemVersion;
            // The transform jobs mark LocalToWorld as changed when they run: wait for them before looking.
            _query.CompleteDependency();
            int shared = TypeManager.GetTypeIndex<RenderMesh>();
            ChunkIterator it;
            if (_submitted && m.StructuralVersion == _structural && Move(l2w, shared, since)) return;

            // Batches by RenderMesh value, then the instances of each batch side by side.
            _batchOf.Clear();
            _values.Clear();
            int total = 0;
            it = _query.Chunks();
            while (it.Next(out Chunk* c))
            {
                int value = c->Archetype->SharedValues[c->Archetype->IndexOf(shared)];
                if (!_batchOf.TryGetValue(value, out int b))
                {
                    _batchOf[value] = b = _values.Count;
                    _values.Add(value);
                    if (_counts.Length < _values.Count) Array.Resize(ref _counts, _values.Count * 2);
                    _counts[b] = 0;
                }
                _counts[b] += c->Count;
                total += c->Count;
            }
            if (_matrices.Length < total) _matrices = new float4x4[Math.Max(total, _matrices.Length * 2)];
            if (_infos.Length < _values.Count * 4) _infos = new int[_values.Count * 8];
            if (_offsets.Length < _values.Count) Array.Resize(ref _offsets, _counts.Length);
            Span<int> at = _offsets.AsSpan(0, _values.Count);
            for (int b = 0, start = 0; b < _values.Count; b++)
            {
                at[b] = start;
                start += _counts[b];
            }
            fixed (float4x4* dst = _matrices)
            {
                it = _query.Chunks();
                while (it.Next(out Chunk* c))
                {
                    ArchetypeData* d = c->Archetype;
                    int b = _batchOf[d->SharedValues[d->IndexOf(shared)]];
                    long bytes = (long)c->Count * sizeof(float4x4);
                    Buffer.MemoryCopy(Chunk.Column(c, d->IndexOf(l2w)), dst + at[b], bytes, bytes);
                    at[b] += c->Count;
                }
            }

            // Asset references and settings per batch.
            List<RenderMesh> values = m._shared.Of<RenderMesh>().Values;
            int bytesUsed = 0;
            for (int b = 0; b < _values.Count; b++)
            {
                RenderMesh r = values[_values[b]];
                AppendRef(ref bytesUsed, r.mesh);
                AppendRef(ref bytesUsed, r.material);
                _infos[b * 4] = _counts[b];
                _infos[b * 4 + 1] = r.layer;
                _infos[b * 4 + 2] = (r.castShadows ? 1 : 0) | (r.receiveShadows ? 2 : 0);
                _infos[b * 4 + 3] = 0;
            }
            Submit(_values.Count, total, bytesUsed);
            _submitted = true;
            _structural = m.StructuralVersion;
        }

        // The same chunks as at the last submit: the matrices of the changed ones, as ranges of their batches. False
        // when the renderer no longer has those batches (another scene).
        bool Move(int l2w, int shared, uint since)
        {
            Span<int> at = _offsets.AsSpan(0, _values.Count);
            at.Clear();
            int ranges = 0, total = 0;
            ChunkIterator it = _query.Chunks();
            // The structure is unchanged, so the previous full submission reserved enough matrix storage.
            fixed (float4x4* dst = _matrices)
            {
                while (it.Next(out Chunk* c))
                {
                    ArchetypeData* d = c->Archetype;
                    int b = _batchOf[d->SharedValues[d->IndexOf(shared)]];
                    int column = d->IndexOf(l2w);
                    if (ChangeFilter.DidChange(Chunk.ChangeVersions(c)[column], since))
                    {
                        if (c->Count > _matrices.Length - total) return false;
                        int prev = (ranges - 1) * 3;
                        if (ranges != 0 && _ranges[prev] == b && _ranges[prev + 1] + _ranges[prev + 2] == at[b])
                        {
                            _ranges[prev + 2] += c->Count;
                        }
                        else
                        {
                            if (_ranges.Length < (ranges + 1) * 3) Array.Resize(ref _ranges, _ranges.Length * 2);
                            _ranges[ranges * 3] = b;
                            _ranges[ranges * 3 + 1] = at[b];
                            _ranges[ranges * 3 + 2] = c->Count;
                            ranges++;
                        }
                        long bytes = (long)c->Count * sizeof(float4x4);
                        Buffer.MemoryCopy(Chunk.Column(c, column), dst + total, bytes, bytes);
                        total += c->Count;
                    }
                    at[b] += c->Count;
                }
            }
            if (ranges == 0 || Native.Api.MoveInstances == null) return ranges == 0;
            fixed (int* r = _ranges)
            fixed (float4x4* matrices = _matrices)
                return Native.Api.MoveInstances(r, ranges, (float*)matrices) != 0;
        }

        void AppendRef(ref int used, string? text)
        {
            text ??= "";
            int need = used + Encoding.UTF8.GetMaxByteCount(text.Length) + 1;
            if (_refs.Length < need) Array.Resize(ref _refs, Math.Max(need, _refs.Length * 2));
            used += Encoding.UTF8.GetBytes(text, 0, text.Length, _refs, used);
            _refs[used++] = 0;
        }

        void Submit(int batches, int instances, int refBytes)
        {
            if (Native.Api.RenderInstances == null) return;
            if (refBytes == 0) _refs[0] = 0;
            fixed (byte* refs = _refs)
            fixed (int* infos = _infos)
            fixed (float4x4* matrices = _matrices)
                Native.Api.RenderInstances(refs, infos, batches, (float*)matrices);
            _drawn = batches > 0;
        }
    }
}
