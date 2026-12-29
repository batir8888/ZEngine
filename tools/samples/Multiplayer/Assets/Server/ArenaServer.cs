using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Networking;
using static System.Buffers.Binary.BinaryPrimitives;

namespace Arena;

[UpdateInGroup(typeof(FixedStepSimulationSystemGroup))]
public sealed class ArenaServer : SystemBase
{
    readonly Dictionary<uint, (uint Id, InputBuffer<byte> Inputs)> _players = new();
    NetworkServer _server = null!;
    ReplicationServer _replicas = null!;
    ulong _tick;

    protected override void OnCreate()
    {
        var port = Protocol.Setting("ZENGINE_SAMPLE_WS_PORT");
        var options = new NetworkOptions { MaxPeers = 8 };
        if (port != null) options = options with { TimeoutSeconds = Protocol.BrowserTimeout };
        _server = new NetworkServer(Protocol.Address, Protocol.Key, options);
        if (port != null)
            Debug.Log($"Arena WebSocket listening on {_server.ListenWebSocket(int.Parse(port))}");
        _replicas = new ReplicationServer(_server, World, Protocol.Schema());
        _server.Connected += Join;
        _server.Disconnected += peer =>
        {
            if (_players.Remove(peer, out var player)) _replicas.Despawn(player.Id);
        };
        _server.OnRpc(Protocol.Move, Receive, Protocol.CommandBytes);
        Debug.Log($"Arena listening on {Protocol.Address}");
    }

    void Join(uint peer)
    {
        var entity = EntityManager.CreateEntity(typeof(Runner));
        EntityManager.SetComponentData(entity, new Runner { Position = new float2(0, peer % 8 - 3.5f) });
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

    protected override void OnUpdate()
    {
        _server.Update();
        foreach (var (peer, player) in _players)
        {
            var inputs = player.Inputs;
            if (inputs.AcknowledgedTick == 0 && inputs.Count < 3) continue; // small lead for jitter
            if (!_replicas.TryGetEntity(player.Id, out var entity)) continue;
            inputs.Consume(out byte buttons); // no movement when all redundant copies were lost
            var runner = Runner.Step(EntityManager.GetComponentData<Runner>(entity), buttons);
            runner.Ack = inputs.AcknowledgedTick;
            EntityManager.SetComponentData(entity, runner);
            if (runner.Ack <= 5 || runner.Ack % 100 == 0)
                Debug.Log($"Arena server peer={peer} ack={runner.Ack} x={runner.Position.x}");
        }
        _replicas.Publish(++_tick);
    }

    protected override void OnDestroy()
    {
        _replicas?.Dispose();
        _server?.Dispose();
    }
}
