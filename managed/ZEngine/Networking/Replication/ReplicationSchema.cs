using System;
using System.Collections.Generic;
using System.Numerics;
using ZEngine.Entities;
using ZEngine.Transforms;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

// Id is scoped to the server session. Neither the local Entity nor its world-specific type indices go on the wire.
public readonly struct NetworkIdentity : IComponentData
{
    public readonly uint Id;
    public readonly uint Owner; // zero for server-owned entities

    internal NetworkIdentity(uint id, uint owner) => (Id, Owner) = (id, owner);
}

// An explicit allowlist of fixed-size codecs. Bump version when the meaning of a field changes without
// changing its size. Both ends sort by the game's stable ids before assigning the bits of a snapshot mask.
public sealed class ReplicationSchema(uint version)
{
    internal abstract class Slot(ushort id, ComponentType type, int size, bool everyTick)
    {
        internal readonly ushort Id = id;
        internal readonly ComponentType Type = type;
        internal readonly int Size = size + (type.IsEnableable ? 1 : 0);
        protected readonly int Payload = size;
        internal readonly bool EveryTick = everyTick;
        internal int Offset;
        internal abstract void Capture(EntityManager em, Entity entity, Span<byte> data);
        internal abstract void Apply(EntityManager em, Entity entity, ReadOnlySpan<byte> data, ulong tick, bool spawn, Delegate? sample);
    }

    sealed class Codec<T>(ushort id, int size, Action<Span<byte>, T> write, Func<ReadOnlySpan<byte>, T> read, bool everyTick)
        : Slot(id, ComponentType.ReadWrite<T>(), size, everyTick) where T : unmanaged, IComponentData
    {
        internal override void Capture(EntityManager em, Entity entity, Span<byte> data)
        {
            if (Type.IsEnableable) data[^1] = em.IsComponentEnabled<T>(entity) ? (byte)1 : (byte)0;
            write(data[..Payload], em.GetComponentData<T>(entity));
        }

        internal override void Apply(EntityManager em, Entity entity, ReadOnlySpan<byte> data, ulong tick, bool spawn, Delegate? sample)
        {
            T value = read(data[..Payload]);
            if (spawn || !em.HasComponent<T>(entity)) em.AddComponentData(entity, value);
            else if (sample == null) em.SetComponentData(entity, value);
            if (Type.IsEnableable) em.SetComponentEnabled<T>(entity, data[^1] != 0);
            ((Action<Entity, ulong, T>?)sample)?.Invoke(entity, tick, value);
        }
    }

    readonly List<Slot> _slots = new();
    internal Slot[] Slots { get; private set; } = null!;
    internal int Size { get; private set; }
    internal ulong Signature { get; private set; }

    public ReplicationSchema Register<T>(ushort id, int size, Action<Span<byte>, T> write, Func<ReadOnlySpan<byte>, T> read,
        bool everyTick = false) where T : unmanaged, IComponentData
    {
        ArgumentNullException.ThrowIfNull(write);
        ArgumentNullException.ThrowIfNull(read);
        if (Slots != null) throw new InvalidOperationException("The schema is already in use");
        if (_slots.Count >= 64) throw new InvalidOperationException("A schema supports up to 64 components");
        var codec = new Codec<T>(id, size, write, read, everyTick);
        if (typeof(T) == typeof(NetworkIdentity) || typeof(T) == typeof(CompanionLink) || codec.Type.IsBuffer || codec.Type.IsSharedComponent)
            throw new ArgumentException($"Cannot replicate {typeof(T).Name}");
        if (size is < 0 or > 1040 || Size + codec.Size > 1040)
            throw new ArgumentOutOfRangeException(nameof(size), "The complete entity must fit within 1040 bytes");
        foreach (Slot slot in _slots)
            if (slot.Id == id || slot.Type == codec.Type) throw new ArgumentException("Duplicate component id or type");
        _slots.Add(codec);
        Size += codec.Size;
        return this;
    }

    public ReplicationSchema RegisterTransform(ushort id, bool everyTick = false)
        => Register<LocalTransform>(id, 32, static (data, t) =>
        {
            WriteSingleLittleEndian(data, t.Position.x);
            WriteSingleLittleEndian(data[4..], t.Position.y);
            WriteSingleLittleEndian(data[8..], t.Position.z);
            WriteSingleLittleEndian(data[12..], t.Rotation.value.x);
            WriteSingleLittleEndian(data[16..], t.Rotation.value.y);
            WriteSingleLittleEndian(data[20..], t.Rotation.value.z);
            WriteSingleLittleEndian(data[24..], t.Rotation.value.w);
            WriteSingleLittleEndian(data[28..], t.Scale);
        }, static data => LocalTransform.FromPositionRotationScale(
            new float3(ReadSingleLittleEndian(data), ReadSingleLittleEndian(data[4..]), ReadSingleLittleEndian(data[8..])),
            new quaternion(ReadSingleLittleEndian(data[12..]), ReadSingleLittleEndian(data[16..]),
                ReadSingleLittleEndian(data[20..]), ReadSingleLittleEndian(data[24..])),
            ReadSingleLittleEndian(data[28..])), everyTick);

    /// <summary>12 bytes per transform. Positions in centimetres relative to the local origin, ±327 m.</summary>
    public ReplicationSchema RegisterQuantizedTransform(ushort id, bool everyTick = false)
        => Register<LocalTransform>(id, 12, QuantizedTransform.Write, QuantizedTransform.Read, everyTick);

    internal void Freeze()
    {
        if (Slots != null) return;
        _slots.Sort((a, b) => a.Id.CompareTo(b.Id));
        Slots = _slots.ToArray();
        int offset = 0;
        // Layout fingerprint for diagnosing incompatible builds, independent of registration order.
        Signature = unchecked((14695981039346656037UL ^ version) * 1099511628211UL);
        foreach (Slot slot in Slots)
        {
            slot.Offset = offset;
            offset += slot.Size;
            ulong descriptor = slot.Id | ((ulong)slot.Size << 16) | (slot.Type.IsEnableable ? 1UL << 32 : 0);
            Signature = unchecked((Signature ^ descriptor) * 1099511628211UL);
        }
    }

    internal int PayloadSize(ulong mask)
    {
        int length = 0;
        while (mask != 0)
        {
            length += Slots[BitOperations.TrailingZeroCount(mask)].Size;
            mask &= mask - 1;
        }
        return length;
    }
}

internal static class ReplicaPacket
{
    internal const int Limit = 1094, Header = 17, Record = 24; // one fragment including method id and scene revision
    internal const byte Spawn = 1, Hide = 2, Delta = 3, Ack = 4;

    internal static void Begin(Span<byte> packet, byte kind, ulong signature, ulong tick)
    {
        packet[0] = kind;
        WriteUInt64LittleEndian(packet[1..], signature);
        WriteUInt64LittleEndian(packet[9..], tick);
    }
}
