using System;
using System.Collections.Generic;
using System.Numerics;
using ZEngine.Entities;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

// Publish once per snapshot, after the simulation. Lifecycle is ordered and reliable. Each delta contains
// absolute values for all changes since the recipient's last ACK, including removals and reversions. This
// needs one timestamp per visible (peer, entity) pair, regardless of RTT, loss or time spent disconnected.
public sealed partial class ReplicationServer : IDisposable
{
    sealed class Replica(Entity entity, NetworkIdentity identity, ReplicationSchema schema)
    {
        internal readonly Entity Entity = entity;
        internal NetworkIdentity Identity = identity;
        internal readonly byte[] Data = new byte[schema.Size];
        internal readonly ulong[] Writes = new ulong[schema.Slots.Length];
        internal ulong Present, Changed;
        internal bool OwnerChanged;
    }

    sealed class Observer
    {
        internal readonly Dictionary<uint, ulong> Confirmed = new();
        internal int Cursor;
    }

    readonly NetworkServer _server;
    readonly EntityManager _em;
    readonly ReplicationSchema _schema;
    readonly Dictionary<uint, Replica> _entities = new();
    readonly Dictionary<uint, Observer> _observers = new();
    readonly List<Replica> _active = new();
    readonly List<uint> _pending = new();
    readonly byte[] _packet = new byte[ReplicaPacket.Limit];
    readonly byte[] _scratch;
    uint _nextId;
    ulong _tick;
    bool _published, _disposed;

    public Func<uint, Entity, bool>? Interest { get; set; }
    public int LastPayloadBytes { get; private set; }

    public ReplicationServer(NetworkServer server, World world, ReplicationSchema schema)
    {
        _server = server;
        _em = world.EntityManager;
        _schema = schema;
        schema.Freeze();
        _scratch = new byte[schema.Size];
        server.Disconnected += Disconnected;
        server.SceneChanging += ForgetObservers;
        server.ReplicaReceived += Acknowledge;
    }

    public uint Spawn(Entity entity, uint owner = 0)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (!_em.Exists(entity) || _em.HasComponent<NetworkIdentity>(entity))
            throw new ArgumentException("Expected a live entity without NetworkIdentity", nameof(entity));
        var identity = new NetworkIdentity(checked(++_nextId), owner);
        _em.AddComponentData(entity, identity);
        _entities.Add(identity.Id, new Replica(entity, identity, _schema));
        return identity.Id;
    }

    public bool TryGetEntity(uint id, out Entity entity)
    {
        entity = _entities.TryGetValue(id, out Replica? replica) ? replica.Entity : Entity.Null;
        return _em.Exists(entity);
    }

    public bool IsOwner(uint peer, uint id)
        => peer != 0 && _entities.TryGetValue(id, out Replica? r) && peer == r.Identity.Owner && _em.Exists(r.Entity);

    public bool TransferOwnership(uint id, uint owner)
    {
        if (!_entities.TryGetValue(id, out Replica? r) || !_em.Exists(r.Entity)) return false;
        if (owner == r.Identity.Owner) return true;
        r.Identity = new NetworkIdentity(id, owner);
        _em.SetComponentData(r.Entity, r.Identity);
        r.OwnerChanged = true;
        return true;
    }

    public bool Despawn(uint id)
    {
        if (!_entities.Remove(id, out Replica? r)) return false;
        if (_em.Exists(r.Entity)) _em.DestroyEntity(r.Entity);
        return true;
    }

    void Disconnected(uint peer)
    {
        _observers.Remove(peer);
        foreach (Replica r in _entities.Values)
            if (r.Identity.Owner == peer) TransferOwnership(r.Identity.Id, 0);
    }

    void ForgetObservers() => _observers.Clear();

    public void Publish(ulong tick)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_published && tick <= _tick) throw new ArgumentOutOfRangeException(nameof(tick), "Snapshot ticks must increase");
        _published = true;
        _tick = tick;
        LastPayloadBytes = 0;
        _active.Clear();
        foreach (Replica r in _entities.Values)
        {
            if (!_em.Exists(r.Entity))
            {
                _entities.Remove(r.Identity.Id);
                continue;
            }
            Capture(r);
            _active.Add(r);
        }

        foreach (uint peer in _server.Peers)
        {
            if (!_server.IsSceneReady(peer)) continue;
            if (!_observers.TryGetValue(peer, out Observer? observer)) _observers[peer] = observer = new Observer();
            if (!Hide(peer, observer)) continue;
            if (!SendChanges(peer, observer, true)) continue;
            SendChanges(peer, observer, false);
        }
    }

    void Capture(Replica r)
    {
        if (r.OwnerChanged) r.Changed = _tick;
        r.OwnerChanged = false;
        for (int i = 0; i < _schema.Slots.Length; i++)
        {
            ReplicationSchema.Slot slot = _schema.Slots[i];
            ulong bit = 1UL << i;
            bool existed = (r.Present & bit) != 0;
            if (_em.HasComponent(r.Entity, slot.Type))
            {
                Span<byte> data = _scratch.AsSpan(0, slot.Size);
                data.Clear();
                slot.Capture(_em, r.Entity, data);
                Span<byte> stored = r.Data.AsSpan(slot.Offset, slot.Size);
                if (existed && !slot.EveryTick && data.SequenceEqual(stored)) continue;
                data.CopyTo(stored);
                r.Present |= bit;
            }
            else if (existed) r.Present &= ~bit;
            else continue;
            r.Changed = r.Writes[i] = _tick;
        }
    }

    bool Hide(uint peer, Observer observer)
    {
        ReplicaPacket.Begin(_packet, ReplicaPacket.Hide, _schema.Signature, _tick);
        int used = ReplicaPacket.Header;
        foreach (uint id in observer.Confirmed.Keys)
        {
            if (_entities.TryGetValue(id, out Replica? r) && (Interest == null || Interest(peer, r.Entity))) continue;
            if (used + 4 > _packet.Length && !Flush(peer, observer, ref used)) return false;
            WriteUInt32LittleEndian(_packet.AsSpan(used), id);
            used += 4;
            _pending.Add(id);
        }
        return Flush(peer, observer, ref used);
    }

    bool SendChanges(uint peer, Observer observer, bool spawn)
    {
        ReplicaPacket.Begin(_packet, spawn ? ReplicaPacket.Spawn : ReplicaPacket.Delta, _schema.Signature, _tick);
        int used = ReplicaPacket.Header;
        int start = spawn ? 0 : observer.Cursor;
        for (int j = 0; j < _active.Count; j++)
        {
            int index = (start + j) % _active.Count;
            Replica r = _active[index];
            bool known = observer.Confirmed.TryGetValue(r.Identity.Id, out ulong baseline);
            if (spawn == known) continue;
            ulong mask = r.Present;
            if (spawn)
            {
                if (Interest != null && !Interest(peer, r.Entity)) continue;
            }
            else
            {
                if (r.Changed <= baseline) continue;
                mask = 0;
                for (int i = 0; i < r.Writes.Length; i++)
                    if (r.Writes[i] > baseline) mask |= 1UL << i;
            }

            int header = ReplicaPacket.Record + (spawn ? 0 : 8);
            ulong values = mask & r.Present;
            if (used + header + _schema.PayloadSize(values) > _packet.Length)
            {
                if (!Flush(peer, observer, ref used)) return false;
                if (!spawn) observer.Cursor = index; // resume here if the transport queue fills
            }
            Span<byte> record = _packet.AsSpan(used);
            WriteUInt32LittleEndian(record, r.Identity.Id);
            WriteUInt32LittleEndian(record[4..], r.Identity.Owner);
            WriteUInt64LittleEndian(record[8..], r.Present);
            WriteUInt64LittleEndian(record[16..], mask);
            if (spawn) _pending.Add(r.Identity.Id);
            else WriteUInt64LittleEndian(record[24..], baseline);
            used += header;
            while (values != 0)
            {
                ReplicationSchema.Slot slot = _schema.Slots[BitOperations.TrailingZeroCount(values)];
                r.Data.AsSpan(slot.Offset, slot.Size).CopyTo(_packet.AsSpan(used));
                used += slot.Size;
                values &= values - 1;
            }
        }
        return Flush(peer, observer, ref used);
    }

    bool Flush(uint peer, Observer observer, ref int used)
    {
        if (used == ReplicaPacket.Header) return true;
        byte kind = _packet[0];
        Delivery delivery = kind == ReplicaPacket.Delta ? Delivery.Unreliable : Delivery.Reliable;
        bool sent = _server.SendReplica(peer, _packet.AsSpan(0, used), delivery);
        if (sent)
        {
            LastPayloadBytes += used;
            foreach (uint id in _pending)
                if (kind == ReplicaPacket.Hide) observer.Confirmed.Remove(id);
                else observer.Confirmed.Add(id, _tick);
        }
        _pending.Clear();
        used = ReplicaPacket.Header;
        return sent;
    }

    void Acknowledge(uint peer, ReadOnlyMemory<byte> packet)
    {
        ReadOnlySpan<byte> data = packet.Span;
        if (data.Length is < ReplicaPacket.Header or > ReplicaPacket.Limit || data[0] != ReplicaPacket.Ack ||
            ReadUInt64LittleEndian(data[1..]) != _schema.Signature || !_observers.TryGetValue(peer, out Observer? observer)) return;
        ulong tick = ReadUInt64LittleEndian(data[9..]);
        if (tick > _tick || (data.Length - ReplicaPacket.Header) % 4 != 0) return;
        for (int i = ReplicaPacket.Header; i < data.Length; i += 4)
        {
            uint id = ReadUInt32LittleEndian(data[i..]);
            if (observer.Confirmed.TryGetValue(id, out ulong last) && tick > last) observer.Confirmed[id] = tick;
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _server.Disconnected -= Disconnected;
        _server.SceneChanging -= ForgetObservers;
        _server.ReplicaReceived -= Acknowledge;
        foreach (Replica r in _entities.Values)
            if (_em.Exists(r.Entity)) _em.RemoveComponent<NetworkIdentity>(r.Entity);
        _entities.Clear();
        _observers.Clear();
        _active.Clear();
    }
}
