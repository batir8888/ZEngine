#nullable enable
using System;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Networking;

namespace Arena;

[UpdateInGroup(typeof(FixedStepSimulationSystemGroup))]
public sealed class ArenaServer : SystemBase
{
    NetworkServer? _server;
    ArenaSimulation? _simulation;
    MatchService? _service;

    protected override void OnCreate()
    {
        if (Protocol.PeerHosted)
        {
            _service = new MatchService(Protocol.Address, Protocol.Version, Protocol.Key,
                new MatchServiceOptions { TimeoutSeconds = MultiplayerPlayMode.Active ? 10 : Protocol.BrowserTimeout });
            Debug.Log($"Arena match service listening on {_service.WebSocketUri}");
            return;
        }
        var port = Protocol.Setting("ZENGINE_SAMPLE_WS_PORT");
        var options = new NetworkOptions { MaxPeers = 8 };
        if (port != null) options = options with { TimeoutSeconds = Protocol.BrowserTimeout };
        _server = new NetworkServer(Protocol.Address, Protocol.Key, options);
        if (port != null)
            Debug.Log($"Arena WebSocket listening on {_server.ListenWebSocket(int.Parse(port))}");
        _simulation = new ArenaSimulation(_server, World);
        Debug.Log($"Arena listening on {Protocol.Address}");
    }

    protected override void OnUpdate()
    {
        _service?.Update();
        _server?.Update();
        _simulation?.Step();
    }

    protected override void OnDestroy()
    {
        _simulation?.Dispose();
        _server?.Dispose();
        _service?.Dispose();
    }
}
