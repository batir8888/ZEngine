#nullable enable
using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Networking;
using static System.Buffers.Binary.BinaryPrimitives;

namespace Arena;

// Player-hosted games must ship their simulation to all eligible hosts.
public sealed class ArenaSimulation : IDisposable
{
    readonly Dictionary<uint, (uint Id, InputBuffer<byte> Inputs)> _players = new();
    readonly NetworkServer _server;
    readonly ReplicationServer _replicas;
    readonly EntityManager _em;
    readonly MatchClient? _match;
    ulong _tick;
    int _steps;
    bool _waiting;

    public ArenaSimulation(NetworkServer server, World world, MatchClient? match = null, ReadOnlyMemory<byte> state = default)
    {
        _server = server;
        _match = match;
        _em = world.EntityManager;
        _replicas = new ReplicationServer(server, world, Protocol.Schema());
        if (!state.IsEmpty)
        {
            _replicas.LoadCheckpoint(state.Span);
            _tick = _replicas.LastTick;
            foreach (uint id in _replicas.NetworkIds)
            {
                if (!_replicas.TryGetEntity(id, out var e)) continue;
                uint owner = _em.GetComponentData<NetworkIdentity>(e).Owner;
                var runner = _em.GetComponentData<Runner>(e);
                _players.Add(owner, (id, new InputBuffer<byte>(initialTick: runner.Ack)));
                Debug.Log($"Arena restored peer={owner} id={id} ack={runner.Ack} score={runner.Score}");
            }
        }
        server.Connected += Join;
        server.Disconnected += Disconnected;
        server.OnRpc(Protocol.Move, Receive, Protocol.CommandBytes);
    }

    void Disconnected(uint peer)
    {
        if (!_players.TryGetValue(peer, out var player)) return;
        if (_match != null) _replicas.TransferOwnership(player.Id, peer);
        else Remove(peer);
    }

    void Remove(uint peer)
    {
        if (_players.Remove(peer, out var player)) _replicas.Despawn(player.Id);
    }

    void Join(uint peer)
    {
        if (_players.ContainsKey(peer)) return;
        var entity = _em.CreateEntity(typeof(Runner));
        _em.SetComponentData(entity, new Runner { Position = new float2(0, peer % 8 - 3.5f) });
        _players.Add(peer, (_replicas.Spawn(entity, peer), new InputBuffer<byte>()));
        Debug.Log($"Arena joined peer={peer}");
    }

    // The authenticated sender determines which entity can move. Clients never supply positions.
    void Receive(uint peer, ReadOnlyMemory<byte> packet)
    {
        if (!_players.TryGetValue(peer, out var player) || !_replicas.IsOwner(peer, player.Id)) return;
        var data = packet.Span;
        if (data.Length < 9 || data.Length > Protocol.CommandBytes) return;
        ulong tick = ReadUInt64LittleEndian(data);
        foreach (byte buttons in data[8..])
        {
            if (tick == 0 || buttons > 15) return;
            player.Inputs.Push(tick--, buttons);
        }
    }

    public void Step()
    {
        if (_match != null)
        {
            // Publish only after the coordinator holds the input watermarks and their effects.
            // Catch up fixed steps accumulated during one checkpoint round trip.
            _steps = Math.Min(8, _steps + 1);
            if (_waiting)
            {
                if (_match.CommittedTick < _tick) return;
                _replicas.Publish(_tick);
                _waiting = false;
            }
            foreach (uint peer in _players.Keys)
            {
                bool present = false;
                foreach (var member in _match.Members) if (member.Id == peer) present = true;
                if (!present) Remove(peer);
            }
            while (_steps > 0) { Simulate(); _steps--; }
            _waiting = _match.Checkpoint(_tick, _replicas.SaveCheckpoint(_tick));
        }
        else
        {
            Simulate();
            _replicas.Publish(_tick);
        }
    }

    void Simulate()
    {
        _tick++;
        foreach (var (peer, player) in _players)
        {
            if (!_server.IsSceneReady(peer)) continue;
            var inputs = player.Inputs;
            if (inputs.AcknowledgedTick == 0 && inputs.Count < 3) continue; // small lead for jitter
            if (!_replicas.TryGetEntity(player.Id, out var entity)) continue;
            inputs.Consume(out byte buttons); // no movement when all redundant copies were lost
            var runner = Runner.Step(_em.GetComponentData<Runner>(entity), buttons);
            runner.Ack = inputs.AcknowledgedTick;
            if (buttons != 0 && runner.Ack % 60 == 0) runner.Score++;
            _em.SetComponentData(entity, runner);
            if (runner.Ack <= 5 || runner.Ack % 100 == 0)
                Debug.Log($"Arena server peer={peer} ack={runner.Ack} x={runner.Position.x} score={runner.Score} id={player.Id}");
        }
    }

    public void Dispose()
    {
        _server.Connected -= Join;
        _server.Disconnected -= Disconnected;
        _replicas.Dispose();
    }
}
