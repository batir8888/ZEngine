#nullable enable
using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Networking;
using static System.Buffers.Binary.BinaryPrimitives;

namespace Arena;

[UpdateInGroup(typeof(FixedStepSimulationSystemGroup))]
public sealed class ArenaClient : SystemBase
{
    readonly bool _auto = Protocol.Setting("ZENGINE_SAMPLE_AUTO") == "1";
    readonly PredictionBuffer<Runner, byte> _prediction = new(default, Runner.Step);
    readonly Dictionary<Entity, (GameObject Body, InterpolationBuffer<Runner> Buffer)> _views = new();
    NetworkClient _client = null!;
    ReplicationClient _replicas = null!;
    MatchClient? _match;
    World? _hostWorld;
    ArenaSimulation? _simulation;
    int _retry;
    Entity _local;
    ulong _latest;
    double _arrival;

    protected override void OnCreate()
    {
        if (Protocol.PeerHosted) FindMatch();
        else Attach(OperatingSystem.IsBrowser()
            ? new NetworkClient(new Uri(Protocol.Setting("ZENGINE_SAMPLE_WS") ?? "ws://127.0.0.1:7777/"), Protocol.Key,
                new NetworkOptions { TimeoutSeconds = Protocol.BrowserTimeout })
            : new NetworkClient(Protocol.Address, Protocol.Key));
        var camera = Camera.main ?? new GameObject("Arena camera").AddComponent<Camera>();
        camera.transform.position = new float3(0, 0, -10);
        camera.transform.rotation = quaternion.identity;
        camera.orthographic = true;
        camera.orthographicSize = 5;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = new Color(0.01f, 0.02f, 0.05f);
        if (ZEngine.Object.FindAnyObjectByType<Light>() == null)
            new GameObject("Arena light").AddComponent<Light>().type = LightType.Directional;
    }

    void FindMatch()
    {
        var uri = new Uri(Protocol.Setting("ZENGINE_SAMPLE_WS") ?? $"ws://{Protocol.Address}/");
        var options = new MatchClientOptions
        {
            Rendezvous = OperatingSystem.IsBrowser() || Protocol.Setting("ZENGINE_SAMPLE_RELAY") == "1" ? null : Protocol.Address,
            Network = new NetworkOptions { TimeoutSeconds = MultiplayerPlayMode.Active ? 10 : Protocol.BrowserTimeout }
        };
        _match = new MatchClient(uri, Protocol.Version, Protocol.Key, options);
        _match.HostStarted += (server, state) =>
        {
            _hostWorld = new World("Arena host");
            _simulation = new ArenaSimulation(server, _hostWorld, _match, state);
            Debug.Log($"Arena host peer={_match.PlayerId} epoch={_match.Epoch} tick={_match.CommittedTick}");
        };
        _match.HostStopped += () =>
        {
            _simulation?.Dispose();
            _simulation = null;
            _hostWorld?.Dispose();
            _hostWorld = null;
        };
        _match.ClientStarted += Attach;
        _match.Failed += error =>
        {
            // Virtual players and the coordinator can start in either order.
            if (error == MatchError.ConnectionLost && _retry++ < 10) return;
            Debug.LogError($"Arena matchmaking failed: {error}");
        };
        _match.FindMatch();
    }

    void Attach(NetworkClient client)
    {
        _replicas?.Dispose();
        _latest = 0;
        _client = client;
        _client.ConnectionFailed += () =>
        {
            if (_match == null) Debug.LogError("Arena connection failed");
        };
        if (_match != null)
            _client.Connected += () => Debug.Log($"Arena connected peer={client.PeerId} host={_match.HostId} route={_match.Route}");
        _client.Disconnected += () => Debug.Log("Arena disconnected");
        _replicas = new ReplicationClient(_client, World, Protocol.Schema());
        _replicas.OnSnapshot<Runner>(Snapshot);
        _replicas.Despawned += entity =>
        {
            if (_views.Remove(entity, out var view)) ZEngine.Object.Destroy(view.Body);
            if (entity == _local) _local = Entity.Null;
        };
    }

    void Snapshot(Entity entity, ulong tick, Runner runner)
    {
        if (tick > _latest)
        {
            _latest = tick;
            _arrival = ZEngine.Time.unscaledTime;
        }
        uint peer = EntityManager.GetComponentData<NetworkIdentity>(entity).Owner;
        bool mine = peer == _client.PeerId;
        if (!_views.TryGetValue(entity, out var view))
        {
            var body = GameObject.CreatePrimitive(mine ? PrimitiveType.Sphere : PrimitiveType.Cube);
            body.name = $"Runner {peer}";
            body.GetComponent<Renderer>()!.color = mine ? new Color(0.1f, 1, 0.7f) : new Color(1, 0.3f, 0.1f);
            var buffer = new InterpolationBuffer<Runner>((a, b, t) =>
                new Runner { Position = math.lerp(a.Position, b.Position, t), Ack = a.Ack }, delayTicks: 3, maxDelayTicks: 7);
            _views.Add(entity, view = (body, buffer));
            if (mine)
            {
                _local = entity;
                _prediction.Reset(runner, runner.Ack);
            }
            Debug.Log($"Arena {(mine ? "local" : "remote")} peer={peer}");
        }
        if (!mine)
            view.Buffer.Push(tick, runner, ZEngine.Time.unscaledTime / ZEngine.Time.fixedDeltaTime);
        else if (_prediction.Reconcile(runner.Ack, runner) && (runner.Ack <= 5 || runner.Ack % 100 == 0))
            Debug.Log($"Arena client peer={peer} ack={runner.Ack} x={runner.Position.x} score={runner.Score}");
    }

    byte ReadButtons(ulong tick)
    {
        if (_auto) return (byte)(tick / 60 % 2 == 0 ? 1 : 2);
        return (byte)((Input.GetKey(KeyCode.D) ? 1 : 0) | (Input.GetKey(KeyCode.A) ? 2 : 0)
            | (Input.GetKey(KeyCode.W) ? 4 : 0) | (Input.GetKey(KeyCode.S) ? 8 : 0));
    }

    protected override void OnUpdate()
    {
        if (_match != null)
        {
            if (_match.Error == MatchError.ConnectionLost && _retry <= 10)
            {
                _match.Dispose();
                FindMatch();
            }
            _match.Update();
            _simulation?.Step();
            if (_match.Client == null) return;
        }
        else _client.Update();
        if (!_client.IsConnected || _local == Entity.Null) return;
        ulong tick = _prediction.LatestTick + 1;
        var predicted = _prediction.Predict(tick, ReadButtons(tick));
        EntityManager.SetComponentData(_local, predicted);

        // Repeat up to two previous commands. Reordered or duplicate copies are harmless on the server.
        Span<byte> data = stackalloc byte[Protocol.CommandBytes];
        WriteUInt64LittleEndian(data, tick);
        int used = 8;
        while (used < data.Length && tick > 0 && _prediction.TryGetInput(tick--, out byte buttons))
            data[used++] = buttons;
        _client.SendRpc(Protocol.Move, data[..used], Delivery.Unreliable);
    }

    internal void Draw()
    {
        // Keep rendering between network updates, even on frames without a fixed step.
        double tick = _latest + (ZEngine.Time.unscaledTime - _arrival) / ZEngine.Time.fixedDeltaTime;
        foreach (var (entity, view) in _views)
        {
            if (entity != _local && view.Buffer.TrySample(tick, out var remote))
                EntityManager.SetComponentData(entity, remote);
            float2 position = EntityManager.GetComponentData<Runner>(entity).Position;
            view.Body.transform.position = new float3(position.x, position.y, 0);
        }
    }

    protected override void OnDestroy()
    {
        _replicas?.Dispose();
        _match?.Dispose();
        _client?.Dispose();
    }
}

[UpdateInGroup(typeof(PresentationSystemGroup))]
public sealed class ArenaPresentation : SystemBase
{
    protected override void OnUpdate() => World.GetExistingSystemManaged<ArenaClient>()?.Draw();
}
