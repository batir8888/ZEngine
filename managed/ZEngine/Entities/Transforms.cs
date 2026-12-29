using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using ZEngine.Entities;

namespace ZEngine.Transforms
{
    // Position, rotation and uniform scale of an entity, relative to its Parent (world space without one). For an
    // entity of a GameObject: the GameObject's world position and rotation, and its localScale.x (changing Scale
    // scales localScale by the same factor). Laid out like the engine's bulk transform calls expect.
    [StructLayout(LayoutKind.Sequential)]
    public struct LocalTransform : IComponentData
    {
        public float3 Position;
        public float Scale;
        public quaternion Rotation;

        public static readonly LocalTransform Identity = new() { Position = float3.zero, Scale = 1f, Rotation = quaternion.identity };

        public static LocalTransform FromPosition(float3 position) => new() { Position = position, Scale = 1f, Rotation = quaternion.identity };
        public static LocalTransform FromPosition(float x, float y, float z) => FromPosition(new float3(x, y, z));
        public static LocalTransform FromRotation(quaternion rotation) => new() { Scale = 1f, Rotation = rotation };
        public static LocalTransform FromScale(float scale) => new() { Scale = scale, Rotation = quaternion.identity };
        public static LocalTransform FromPositionRotation(float3 position, quaternion rotation) => new() { Position = position, Scale = 1f, Rotation = rotation };
        public static LocalTransform FromPositionRotationScale(float3 position, quaternion rotation, float scale) => new() { Position = position, Scale = scale, Rotation = rotation };
        public static LocalTransform FromMatrix(float4x4 matrix)
        {
            float3 x = matrix.c0.xyz;
            float scale = math.length(x);
            return new LocalTransform
            {
                Position = matrix.c3.xyz,
                Scale = scale,
                Rotation = new quaternion(new float3x3(matrix.c0.xyz / scale, matrix.c1.xyz / scale, matrix.c2.xyz / scale)),
            };
        }

        public readonly float3 Right() => math.mul(Rotation, math.right());
        public readonly float3 Up() => math.mul(Rotation, math.up());
        public readonly float3 Forward() => math.mul(Rotation, math.forward());

        public readonly float4x4 ToMatrix() => float4x4.TRS(Position, Rotation, new float3(Scale));
        public readonly float4x4 ToInverseMatrix() => math.inverse(ToMatrix());

        public readonly float3 TransformPoint(float3 point) => Position + math.mul(Rotation, point * Scale);
        public readonly float3 TransformDirection(float3 direction) => math.mul(Rotation, direction);
        public readonly quaternion TransformRotation(quaternion rotation) => math.mul(Rotation, rotation);
        public readonly float TransformScale(float scale) => scale * Scale;
        public readonly float3 InverseTransformPoint(float3 point) => math.mul(math.inverse(Rotation), point - Position) / Scale;
        public readonly float3 InverseTransformDirection(float3 direction) => math.mul(math.inverse(Rotation), direction);
        public readonly LocalTransform TransformTransform(in LocalTransform child) => new()
        {
            Position = TransformPoint(child.Position),
            Scale = Scale * child.Scale,
            Rotation = math.mul(Rotation, child.Rotation),
        };

        public readonly LocalTransform WithPosition(float3 position) => new() { Position = position, Scale = Scale, Rotation = Rotation };
        public readonly LocalTransform WithPosition(float x, float y, float z) => WithPosition(new float3(x, y, z));
        public readonly LocalTransform WithRotation(quaternion rotation) => new() { Position = Position, Scale = Scale, Rotation = rotation };
        public readonly LocalTransform WithScale(float scale) => new() { Position = Position, Scale = scale, Rotation = Rotation };

        public readonly LocalTransform Translate(float3 translation) => WithPosition(Position + translation);
        public readonly LocalTransform ApplyScale(float scale) => WithScale(Scale * scale);
        public readonly LocalTransform Rotate(quaternion rotation) => WithRotation(math.mul(rotation, Rotation));
        public readonly LocalTransform RotateX(float angle) => Rotate(quaternion.RotateX(angle));
        public readonly LocalTransform RotateY(float angle) => Rotate(quaternion.RotateY(angle));
        public readonly LocalTransform RotateZ(float angle) => Rotate(quaternion.RotateZ(angle));

        public override readonly string ToString() => $"LocalTransform(Position: {Position}, Rotation: {Rotation}, Scale: {Scale})";
    }

    // The entity's transform in world space, computed by the transform systems from LocalTransform and Parent.
    public struct LocalToWorld : IComponentData
    {
        public float4x4 Value;

        public readonly float3 Position => Value.c3.xyz;
        public readonly float3 Right => math.normalize(Value.c0.xyz);
        public readonly float3 Up => math.normalize(Value.c1.xyz);
        public readonly float3 Forward => math.normalize(Value.c2.xyz);
        public readonly quaternion Rotation => new(new float3x3(Right, Up, Forward));
    }

    // Makes LocalTransform relative to another entity (a GameObject's entity works too).
    public struct Parent : IComponentData
    {
        public Entity Value;
    }

    // Root entities: LocalToWorld straight from LocalTransform, only in chunks where LocalTransform changed.
    [UpdateInGroup(typeof(TransformSystemGroup))]
    public partial struct LocalToWorldSystem : ISystem
    {
        EntityQuery _roots;
        EntityQuery _children;
        EntityQuery _changed;
        Hierarchy _hierarchy;
        int _structure;

        public void OnCreate(ref SystemState state)
        {
            _roots = state.GetEntityQuery(new EntityQueryDesc
            {
                All = new[] { ComponentType.ReadOnly<LocalTransform>(), ComponentType.ReadWrite<LocalToWorld>() },
                None = new[] { ComponentType.ReadOnly<Parent>() },
            });
            _roots.SetChangedVersionFilter(ComponentType.ReadOnly<LocalTransform>());
            _hierarchy = new Hierarchy();
            _changed = state.GetEntityQuery(new EntityQueryDesc {
                Any = new[] { ComponentType.ReadOnly<LocalTransform>(), ComponentType.ReadOnly<Parent>() },
                Options = EntityQueryOptions.IncludeDisabledEntities | EntityQueryOptions.IncludePrefab
            });
            _changed.SetChangedVersionFilter(new[] { ComponentType.ReadOnly<LocalTransform>(), ComponentType.ReadOnly<Parent>() });
            _children = state.GetEntityQuery(ComponentType.ReadOnly<LocalTransform>(), ComponentType.ReadOnly<Parent>(), ComponentType.ReadWrite<LocalToWorld>());
        }

        public void OnUpdate(ref SystemState state)
        {
            if (!_roots.IsEmpty)
            {
                var roots = new RootJob
                {
                    Local = state.GetComponentTypeHandle<LocalTransform>(true),
                    World = state.GetComponentTypeHandle<LocalToWorld>(),
                };
                roots.ScheduleParallel(_roots);
            }
            bool structureChanged = _structure != state.EntityManager.StructuralVersion;
            _structure = state.EntityManager.StructuralVersion;
            if (structureChanged) _hierarchy.Nodes.Clear();
            if (!_children.IsEmpty && (structureChanged || !_changed.IsEmpty))
            {
                _hierarchy.Pass++;
                var children = new ChildJob
                {
                    Tree = _hierarchy,
                    Since = structureChanged ? 0 : state.LastSystemVersion,
                    Local = state.GetComponentTypeHandle<LocalTransform>(true),
                    Parents = state.GetComponentTypeHandle<Parent>(true),
                    World = state.GetComponentTypeHandle<LocalToWorld>(),
                    LocalLookup = state.GetComponentLookup<LocalTransform>(true),
                    ParentLookup = state.GetComponentLookup<Parent>(true),
                };
                children.Run(_children);
            }
        }

        struct RootJob : IJobChunk
        {
            public ComponentTypeHandle<LocalTransform> Local;
            public ComponentTypeHandle<LocalToWorld> World;

            public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
            {
                var local = chunk.GetReadOnlySpan(ref Local);
                var world = chunk.GetSpan(ref World);
                for (int i = 0; i < local.Length; i++) world[i].Value = local[i].ToMatrix();
            }
        }

        // Shared by all chunks of one pass. Unwind each parent chain once, including ancestors
        // without LocalToWorld, and only stamp a column when a matrix actually changes.
        sealed class Hierarchy
        {
            internal struct Node
            {
                public LocalTransform World;
                public ulong Pass;
                public bool Visiting, Changed;
            }
            internal readonly Dictionary<Entity, Node> Nodes = new();
            internal readonly List<Entity> Chain = new();
            internal ulong Pass;
        }

        struct ChildJob : IJobChunk
        {
            public Hierarchy Tree;
            public uint Since;
            public ComponentTypeHandle<LocalTransform> Local;
            public ComponentTypeHandle<Parent> Parents;
            public ComponentTypeHandle<LocalToWorld> World;
            public ComponentLookup<LocalTransform> LocalLookup;
            public ComponentLookup<Parent> ParentLookup;

            Hierarchy.Node Resolve(Entity e)
            {
                var chain = Tree.Chain;
                chain.Clear();
                Hierarchy.Node parent = default;
                while (LocalLookup.HasComponent(e))
                {
                    Tree.Nodes.TryGetValue(e, out var node);
                    if (node.Pass == Tree.Pass)
                    {
                        if (!node.Visiting) parent = node;
                        break;
                    }
                    node.Visiting = true;
                    node.Pass = Tree.Pass;
                    Tree.Nodes[e] = node;
                    chain.Add(e);
                    if (!ParentLookup.TryGetComponent(e, out Parent p)) break;
                    e = p.Value;
                }
                for (int i = chain.Count - 1; i >= 0; i--)
                {
                    Entity current = chain[i];
                    var node = Tree.Nodes[current];
                    node.Visiting = false;
                    node.Changed = parent.Changed || Since == 0 || LocalLookup.DidChange(current, Since)
                        || ParentLookup.DidChange(current, Since);
                    if (node.Changed)
                    {
                        var local = LocalLookup[current];
                        node.World = parent.Pass == 0 ? local : parent.World.TransformTransform(local);
                    }
                    Tree.Nodes[current] = node;
                    parent = node;
                }
                return parent;
            }

            public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
            {
                var entities = chunk.GetEntities();
                var old = chunk.GetReadOnlySpan(ref World);
                scoped Span<LocalToWorld> write = default;
                for (int i = 0; i < entities.Length; i++)
                {
                    var node = Resolve(entities[i]);
                    if (!node.Changed) continue;
                    var matrix = node.World.ToMatrix();
                    if (old[i].Value.Equals(matrix)) continue;
                    if (write.IsEmpty) write = chunk.GetSpan(ref World);
                    write[i].Value = matrix;
                }
            }
        }
    }
}
