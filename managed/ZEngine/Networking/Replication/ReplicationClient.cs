using System;
using System.Collections.Generic;
using System.Numerics;
using ZEngine.Entities;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

// A client owns its local mirrors only. Supply a factory to instantiate a prefab or return a GameObject's
// companion entity in the default world. Despawn, leaving the area of interest and disconnect destroy mirrors.
public sealed class ReplicationClient : IDisposable
{
    readonly NetworkClient _client;
    readonly EntityManager _em;
    readonly ReplicationSchema _schema;
    readonly Dictionary<uint, (Entity Entity, ulong Tick)> _entities = new();
    readonly Delegate?[] _samples;
    bool _disposed;

    public Func<NetworkIdentity, Entity>? Factory { get; set; }
    public event Action<Entity>? Spawned;
    public event Action<Entity>? Despawned;
    public event Action<Entity, uint>? OwnershipChanged;
    public ulong LastTick { get; private set; }
    public bool SchemaMismatch { get; private set; }
    public int Count => _entities.Count;

    public ReplicationClient(NetworkClient client, World world, ReplicationSchema schema)
    {
        _client = client;
        _em = world.EntityManager;
        _schema = schema;
        schema.Freeze();
        _samples = new Delegate?[schema.Slots.Length];
        client.Disconnected += Reset;
        client.SceneChanging += Reset;
        client.ReplicaReceived += Receive;
    }

    public bool TryGetEntity(uint id, out Entity entity)
    {
        entity = _entities.TryGetValue(id, out var r) ? r.Entity : Entity.Null;
        return _em.Exists(entity);
    }

    // Interpolation or reconciliation takes over subsequent writes. New components still get their first
    // authoritative value immediately. A null callback restores direct replication.
    public void OnSnapshot<T>(Action<Entity, ulong, T>? sample) where T : unmanaged, IComponentData
    {
        for (int i = 0; i < _schema.Slots.Length; i++)
            if (_schema.Slots[i].Type == ComponentType.ReadWrite<T>())
            {
                _samples[i] = sample;
                return;
            }
        throw new ArgumentException($"Unregistered component {typeof(T).Name}");
    }

    void Receive(ReadOnlyMemory<byte> packet)
    {
        ReadOnlySpan<byte> data = packet.Span;
        if (data.Length is < ReplicaPacket.Header or > ReplicaPacket.Limit || !_em.IsCreated) return;
        byte kind = data[0];
        if (kind is not (ReplicaPacket.Spawn or ReplicaPacket.Hide or ReplicaPacket.Delta)) return;
        if (ReadUInt64LittleEndian(data[1..]) != _schema.Signature)
        {
            SchemaMismatch = true;
            return;
        }
        ulong tick = ReadUInt64LittleEndian(data[9..]);
        data = data[ReplicaPacket.Header..];
        LastTick = Math.Max(LastTick, tick);
        if (kind == ReplicaPacket.Hide)
        {
            if (data.Length % 4 != 0) return;
            for (int i = 0; i < data.Length; i += 4) Remove(ReadUInt32LittleEndian(data[i..]));
            return;
        }

        bool spawn = kind == ReplicaPacket.Spawn;
        int header = ReplicaPacket.Record + (spawn ? 0 : 8);
        Span<byte> ack = stackalloc byte[ReplicaPacket.Limit];
        int used = ReplicaPacket.Header;
        while (!data.IsEmpty)
        {
            if (data.Length < header) return;
            var identity = new NetworkIdentity(ReadUInt32LittleEndian(data), ReadUInt32LittleEndian(data[4..]));
            ulong present = ReadUInt64LittleEndian(data[8..]);
            ulong mask = ReadUInt64LittleEndian(data[16..]);
            ulong baseline = spawn ? 0 : ReadUInt64LittleEndian(data[24..]);
            if (identity.Id == 0 || (spawn && mask != present) ||
                (_schema.Slots.Length < 64 && ((mask | present) >> _schema.Slots.Length) != 0)) return;
            int length = _schema.PayloadSize(mask & present);
            if (data.Length < header + length) return;
            ReadOnlySpan<byte> values = data.Slice(header, length);
            data = data[(header + length)..];

            Entity entity;
            bool ownerChanged = false;
            if (spawn)
            {
                if (_entities.ContainsKey(identity.Id)) continue;
                entity = Factory?.Invoke(identity) ?? _em.CreateEntity();
                if (!_em.Exists(entity) || _em.HasComponent<NetworkIdentity>(entity))
                    throw new InvalidOperationException("The replica factory must return a live, untracked entity");
                _em.AddComponentData(entity, identity);
            }
            else
            {
                // A delta can overtake a reliable hide + re-entry. Never apply or ACK that delta against
                // the previous incarnation, even if its network id happens to be visible locally.
                if (!_entities.TryGetValue(identity.Id, out var r) || r.Tick < baseline || r.Tick >= tick ||
                    !_em.Exists(r.Entity)) continue;
                entity = r.Entity;
                ownerChanged = _em.GetComponentData<NetworkIdentity>(entity).Owner != identity.Owner;
                if (ownerChanged) _em.SetComponentData(entity, identity);
                WriteUInt32LittleEndian(ack[used..], identity.Id);
                used += 4;
            }
            _entities[identity.Id] = (entity, tick);
            while (mask != 0)
            {
                int i = BitOperations.TrailingZeroCount(mask);
                ReplicationSchema.Slot slot = _schema.Slots[i];
                if ((present & (1UL << i)) == 0) _em.RemoveComponent(entity, slot.Type);
                else
                {
                    slot.Apply(_em, entity, values[..slot.Size], tick, spawn, _samples[i]);
                    values = values[slot.Size..];
                }
                mask &= mask - 1;
            }
            if (spawn) Spawned?.Invoke(entity);
            if (ownerChanged) OwnershipChanged?.Invoke(entity, identity.Owner);
        }
        if (used > ReplicaPacket.Header)
        {
            ReplicaPacket.Begin(ack, ReplicaPacket.Ack, _schema.Signature, tick);
            _client.SendReplica(ack[..used], Delivery.Unreliable);
        }
    }

    void Remove(uint id)
    {
        if (!_entities.Remove(id, out var r) || !_em.Exists(r.Entity)) return;
        Despawned?.Invoke(r.Entity);
        if (_em.Exists(r.Entity)) _em.DestroyEntity(r.Entity);
    }

    void Reset()
    {
        foreach (uint id in _entities.Keys) Remove(id);
        LastTick = 0;
        SchemaMismatch = false;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _client.ReplicaReceived -= Receive;
        _client.Disconnected -= Reset;
        _client.SceneChanging -= Reset;
        Reset();
    }
}
