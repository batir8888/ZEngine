using System;
using System.Collections.Generic;
using System.IO;
using ZEngine.Entities;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

public sealed partial class ReplicationServer
{
    const int StateHeader = 36;
    public ulong LastTick => _tick;
    public IReadOnlyCollection<uint> NetworkIds => _entities.Keys;

    /// <summary>Capture every live replica, independently of interest and delta ACKs. Include game-only
    /// state (e.g. RNG and processed action counters) in the optional payload. Nothing is published.</summary>
    public byte[] SaveCheckpoint(ulong tick, ReadOnlySpan<byte> gameState = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (tick < _tick) throw new ArgumentOutOfRangeException(nameof(tick));
        var scene = _server.Scene;
        using var buffer = new MemoryStream();
        Span<byte> header = stackalloc byte[StateHeader];
        "ZMC1"u8.CopyTo(header);
        WriteUInt64LittleEndian(header[4..], _schema.Signature);
        WriteUInt64LittleEndian(header[12..], tick);
        WriteUInt32LittleEndian(header[20..], _nextId);
        WriteUInt32LittleEndian(header[24..], scene.Revision);
        WriteInt32LittleEndian(header[28..], scene.Index);
        int count = 0;
        buffer.Position = StateHeader;
        Span<byte> record = stackalloc byte[16];
        foreach (var replica in _entities.Values)
        {
            if (!_em.Exists(replica.Entity)) continue;
            ulong mask = 0;
            int length = 0;
            for (int i = 0; i < _schema.Slots.Length; i++)
            {
                var slot = _schema.Slots[i];
                if (!_em.HasComponent(replica.Entity, slot.Type)) continue;
                var bytes = _scratch.AsSpan(length, slot.Size);
                bytes.Clear();
                slot.Capture(_em, replica.Entity, bytes);
                mask |= 1UL << i;
                length += slot.Size;
            }
            WriteUInt32LittleEndian(record, replica.Identity.Id);
            WriteUInt32LittleEndian(record[4..], replica.Identity.Owner);
            WriteUInt64LittleEndian(record[8..], mask);
            buffer.Write(record);
            buffer.Write(_scratch, 0, length);
            count++;
        }
        buffer.Write(gameState);
        WriteInt32LittleEndian(header[32..], count);
        buffer.Position = 0;
        buffer.Write(header);
        return buffer.ToArray();
    }

    /// <summary>Restore into a fresh authority before admitting clients. Returns the game-only payload.
    /// The new transport uses the same lobby player IDs and sends full baselines to all clients.</summary>
    public byte[] LoadCheckpoint(ReadOnlySpan<byte> state)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_published || _nextId != 0 || _server.Peers.Count != 0)
            throw new InvalidOperationException("Load a checkpoint before spawning entities or admitting players.");
        if (state.Length < StateHeader || !state[..4].SequenceEqual("ZMC1"u8) ||
            ReadUInt64LittleEndian(state[4..]) != _schema.Signature) throw new InvalidDataException("Incompatible checkpoint.");
        ulong tick = ReadUInt64LittleEndian(state[12..]);
        uint nextId = ReadUInt32LittleEndian(state[20..]), revision = ReadUInt32LittleEndian(state[24..]);
        int index = ReadInt32LittleEndian(state[28..]), count = ReadInt32LittleEndian(state[32..]);
        state = state[StateHeader..];
        if (count < 0 || count > state.Length / 16 || index < 0) throw new InvalidDataException();
        var created = new List<Entity>();
        try
        {
            for (int n = 0; n < count; n++)
            {
                if (state.Length < 16) throw new InvalidDataException();
                var identity = new NetworkIdentity(ReadUInt32LittleEndian(state), ReadUInt32LittleEndian(state[4..]));
                ulong mask = ReadUInt64LittleEndian(state[8..]);
                state = state[16..];
                if (identity.Id == 0 || identity.Id > nextId || _entities.ContainsKey(identity.Id) ||
                    (_schema.Slots.Length < 64 && mask >> _schema.Slots.Length != 0) ||
                    _schema.PayloadSize(mask) > state.Length) throw new InvalidDataException();
                var entity = _em.CreateEntity();
                created.Add(entity);
                _em.AddComponentData(entity, identity);
                for (int i = 0; i < _schema.Slots.Length; i++)
                {
                    if ((mask & (1UL << i)) == 0) continue;
                    var slot = _schema.Slots[i];
                    slot.Apply(_em, entity, state[..slot.Size], tick, true, null);
                    state = state[slot.Size..];
                }
                _entities.Add(identity.Id, new Replica(entity, identity, _schema));
            }
        }
        catch
        {
            foreach (var entity in created) if (_em.Exists(entity)) _em.DestroyEntity(entity);
            _entities.Clear();
            throw;
        }
        _server.RestoreScene(revision, index);
        _nextId = nextId;
        _tick = tick;
        _published = true;
        return state.ToArray();
    }
}
