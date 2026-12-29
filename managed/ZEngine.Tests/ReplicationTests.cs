using System;
using System.Collections.Generic;
using System.Net;
using System.Threading;
using Xunit;
using ZEngine.Entities;
using ZEngine.Networking;
using ZEngine.Transforms;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Tests;

public sealed class ReplicationTests
{
    struct Health : IComponentData, IEnableableComponent { public int Value; }
    struct LocalOnly : IComponentData { public int Secret; }
    struct Marker : IComponentData { }

    [Fact]
    public void QuantizedTransformsAreBoundedAndIgnoreQuaternionSign()
    {
        var packed = new byte[12];
        var inverse = new byte[12];
        for (int i = 0; i < 128; i++)
        {
            var rotation = quaternion.Euler(i * 0.027f, -i * 0.13f, i * 0.1f);
            var value = LocalTransform.FromPositionRotationScale(new float3(1.234f, -327.68f, 327.67f), rotation, 1.25f);
            QuantizedTransform.Write(packed, value);
            QuantizedTransform.Write(inverse, value.WithRotation(new quaternion(-rotation.value)));
            Assert.Equal(packed, inverse);
            var decoded = QuantizedTransform.Read(packed);
            Assert.True(math.distance(value.Position, decoded.Position) < 0.005f);
            Assert.True(math.abs(math.dot(value.Rotation, decoded.Rotation)) > 0.99999f);
            Assert.Equal(value.Scale, decoded.Scale);
        }
        Assert.Throws<ArgumentOutOfRangeException>(() => QuantizedTransform.Write(packed, LocalTransform.FromPosition(400, 0, 0)));
    }

    static ReplicationSchema Schema(bool reverse = false)
    {
        var schema = new ReplicationSchema(3);
        if (reverse) schema.RegisterTransform(43);
        schema.Register<Health>(11, 4, (bytes, hp) => WriteInt32LittleEndian(bytes, hp.Value),
            bytes => new Health { Value = ReadInt32LittleEndian(bytes) });
        schema.Register<Marker>(7, 0, (_, _) => { }, _ => default);
        if (!reverse) schema.RegisterTransform(43);
        return schema;
    }

    // Both endpoints use real sockets. Only the network clock is simulated.
    sealed class Game : IDisposable
    {
        readonly World authority = new("Authority"), mirror = new("Mirror");
        internal readonly NetworkServer Server;
        internal readonly NetworkClient Client;
        internal readonly ReplicationServer Source;
        internal readonly ReplicationClient Target;
        internal EntityManager Host => authority.EntityManager;
        internal EntityManager Local => mirror.EntityManager;
        internal ulong Tick;

        internal Game(NetworkOptions? options = null, ReplicationSchema? target = null)
        {
            Server = new NetworkServer(new IPEndPoint(IPAddress.Loopback, 0), new byte[32], options);
            Client = new NetworkClient(Server.LocalEndPoint, new byte[32], options);
            Source = new ReplicationServer(Server, authority, Schema());
            Target = new ReplicationClient(Client, mirror, target ?? Schema(true));
        }

        internal void Until(Func<bool> done, NetworkClient? other = null)
        {
            for (int i = 0; i < 1800; i++)
            {
                double now = Tick / 120.0;
                Server.Update(now);
                Client.Update(now);
                other?.Update(now);
                Source.Publish(Tick++);
                if (done()) return;
                if (i % 32 == 31) Thread.Sleep(1);
            }
            Assert.Fail($"Replication did not converge at tick {Tick}, peers={Server.Peers.Count}, entities={Target.Count}");
        }

        public void Dispose()
        {
            Target.Dispose();
            Source.Dispose();
            Client.Dispose();
            Server.Dispose();
            mirror.Dispose();
            authority.Dispose();
        }
    }

    [Fact]
    public void SpawnDeltaAndDespawnPreserveLocalDataAndEntityVersions()
    {
        using var g = new Game();
        Entity serverEntity = g.Host.CreateEntity();
        g.Host.AddComponentData(serverEntity, LocalTransform.FromPosition(1, 2, 3));
        g.Host.AddComponentData(serverEntity, new Health { Value = 50 });
        g.Host.AddComponentData(serverEntity, new LocalOnly { Secret = 123 });
        g.Local.CreateEntity(); // server and client handles must differ
        g.Target.Factory = _ => g.Local.CreateEntity(typeof(LocalOnly));
        var id = g.Source.Spawn(serverEntity);
        Assert.Throws<ArgumentException>(() => g.Source.Spawn(serverEntity));
        g.Until(() => g.Target.Count == 1);
        Assert.True(g.Target.TryGetEntity(id, out Entity local));
        Assert.NotEqual(serverEntity, local);
        Assert.Equal(0, g.Local.GetComponentData<LocalOnly>(local).Secret);
        Assert.Equal(50, g.Local.GetComponentData<Health>(local).Value);
        Assert.Equal(new float3(1, 2, 3), g.Local.GetComponentData<LocalTransform>(local).Position);

        g.Host.SetComponentData(serverEntity, new Health { Value = 10 });
        g.Host.SetComponentEnabled<Health>(serverEntity, false);
        g.Host.AddComponent<Marker>(serverEntity);
        g.Until(() => g.Source.LastPayloadBytes > 0);
        Assert.Equal(ReplicaPacket.Header + ReplicaPacket.Record + 8 + 5, g.Source.LastPayloadBytes);
        g.Until(() => g.Source.LastPayloadBytes == 0);
        Assert.Equal(10, g.Local.GetComponentData<Health>(local).Value);
        Assert.False(g.Local.IsComponentEnabled<Health>(local));
        Assert.True(g.Local.HasComponent<Marker>(local));
        g.Host.RemoveComponent<Health>(serverEntity);
        g.Until(() => !g.Local.HasComponent<Health>(local));

        g.Host.DestroyEntity(serverEntity);
        Entity replacement = g.Host.CreateEntity();
        uint replacementId = g.Source.Spawn(replacement);
        Assert.NotEqual(id, replacementId);
        g.Until(() => g.Target.TryGetEntity(replacementId, out _));
        Assert.False(g.Local.Exists(local));
        Assert.False(g.Target.TryGetEntity(id, out _));
        Assert.True(g.Source.Despawn(replacementId));
        g.Until(() => g.Target.Count == 0);
        Assert.Equal(1, g.Local.EntityCount);
        Assert.Throws<ArgumentOutOfRangeException>(() => g.Source.Publish(g.Tick - 1));
    }

    [Fact]
    public void LossReorderingVisibilityOwnershipAndLateJoinConverge()
    {
        var options = new NetworkOptions { PacketLoss = 0.18, LatencySeconds = 0.055, JitterSeconds = 0.05, RandomSeed = 17 };
        using var g = new Game(options);
        g.Until(() => g.Client.IsConnected);
        uint first = g.Client.PeerId;
        Entity player = g.Host.CreateEntity(typeof(Health));
        uint id = g.Source.Spawn(player, first);
        g.Source.Interest = (peer, e) => e != player || peer == first;
        for (int i = 0; i < 80; i++)
        {
            Entity e = g.Host.CreateEntity();
            g.Host.AddComponentData(e, LocalTransform.FromPosition(i, 2, 0));
            g.Source.Spawn(e);
        }
        g.Until(() => g.Target.Count == 81);
        using var second = new NetworkClient(g.Server.LocalEndPoint, new byte[32], options);
        using var world = new World("Late");
        using var late = new ReplicationClient(second, world, Schema());
        g.Until(() => late.Count == 80, second);
        Assert.False(late.TryGetEntity(id, out _));
        Assert.False(g.Source.IsOwner(second.PeerId, id));
        Assert.True(g.Source.IsOwner(first, id));
        g.Source.Interest = null;
        g.Until(() => late.TryGetEntity(id, out _), second);
        Assert.True(late.TryGetEntity(id, out Entity remote));
        Assert.Equal(first, world.EntityManager.GetComponentData<NetworkIdentity>(remote).Owner);
        uint changedOwner = 0;
        late.OwnershipChanged += (_, peer) => changedOwner = peer;
        Assert.True(g.Source.TransferOwnership(id, second.PeerId));
        Assert.False(g.Source.IsOwner(first, id));
        Assert.True(g.Source.IsOwner(second.PeerId, id));
        Assert.True(g.Target.TryGetEntity(id, out Entity local));

        for (int i = 1; i < 60; i++)
        {
            g.Host.SetComponentData(player, new Health { Value = i });
            g.Until(() => true, second);
        }
        g.Host.SetComponentData(player, new Health { Value = 0 }); // revert even if the last update was lost
        g.Until(() => changedOwner == second.PeerId && g.Source.LastPayloadBytes == 0, second);
        Assert.Equal(0, g.Local.GetComponentData<Health>(local).Value);
        Assert.Equal(0, world.EntityManager.GetComponentData<Health>(remote).Value);
        second.Reconnect();
        Assert.Equal(0, late.Count);
        g.Until(() => late.Count == 81, second);
        Assert.True(late.TryGetEntity(id, out Entity after));
        Assert.NotEqual(remote, after);
        Assert.Equal(0u, world.EntityManager.GetComponentData<NetworkIdentity>(after).Owner);
        Assert.True(g.Server.Statistics.DroppedPackets > 0);
    }

    [Fact]
    public void WebSocketAndUdpShareAuthoritativeTicksOwnershipScenesAndReconnect()
    {
        using var g = new Game(new NetworkOptions { MaxPeers = 2 });
        using var web = new NetworkClient(g.Server.ListenWebSocket(), new byte[32]);
        using var world = new World("WebSocket");
        using var replica = new ReplicationClient(web, world, Schema());
        var em = world.EntityManager;

        void Until(Func<bool> done)
        {
            long start = Environment.TickCount64;
            while (!done() && Environment.TickCount64 - start < 15000)
            {
                g.Server.Update();
                g.Client.Update();
                web.Update();
                g.Source.Publish(++g.Tick);
                Thread.Sleep(1);
            }
            Assert.True(done(), $"Timeout at tick {g.Tick}, peers={g.Server.Peers.Count}, web={web.PeerId}");
        }

        Until(() => g.Client.IsConnected && web.IsConnected);
        Assert.NotEqual(g.Client.PeerId, web.PeerId);
        Assert.Equal(2, g.Server.Peers.Count);
        var player = g.Host.CreateEntity(typeof(Health));
        uint id = g.Source.Spawn(player, web.PeerId);
        Until(() => g.Target.Count == 1 && replica.Count == 1);
        Assert.Equal(g.Target.LastTick, replica.LastTick);
        Assert.True(g.Target.TryGetEntity(id, out var native));
        Assert.True(replica.TryGetEntity(id, out var browser));
        Assert.Equal(web.PeerId, g.Local.GetComponentData<NetworkIdentity>(native).Owner);

        int calls = 0;
        g.Server.OnRpc(1, (peer, bytes) =>
        {
            calls++;
            if (g.Source.IsOwner(peer, id)) g.Host.SetComponentData(player, new Health { Value = bytes.Span[0] });
        }, 1);
        Assert.True(web.SendRpc(1, [9], Delivery.Unreliable));
        Assert.True(g.Client.SendRpc(1, [7]));
        Until(() => calls == 2 && g.Local.GetComponentData<Health>(native).Value == 9 &&
            em.GetComponentData<Health>(browser).Value == 9);
        Assert.True(g.Source.TransferOwnership(id, g.Client.PeerId));
        Until(() => em.GetComponentData<NetworkIdentity>(browser).Owner == g.Client.PeerId);

        uint revision = 0;
        web.SceneRequested += (scene, token) => { Assert.Equal(3, scene); revision = token; };
        g.Client.SceneRequested += (_, token) => Assert.True(g.Client.ConfirmScene(token));
        g.Server.ChangeScene(3);
        Until(() => revision != 0 && g.Server.IsSceneReady(g.Client.PeerId) && g.Target.Count == 1);
        Assert.False(g.Server.IsSceneReady(web.PeerId));
        Assert.Equal(0, replica.Count);
        Assert.True(web.ConfirmScene(revision));
        Until(() => replica.Count == 1);
        uint oldId = web.PeerId;
        revision = 0;
        web.Reconnect();
        Assert.Equal(0, replica.Count);
        Until(() => revision != 0);
        Assert.NotEqual(oldId, web.PeerId);
        Assert.True(web.ConfirmScene(revision));
        Until(() => g.Server.Peers.Count == 2 && replica.Count == 1);
        Assert.DoesNotContain(oldId, g.Server.Peers);
        Assert.True(replica.TryGetEntity(id, out var fresh));
        Assert.Equal(9, em.GetComponentData<Health>(fresh).Value);
        Assert.True(g.Client.SendRpc(1, [6]));
        Until(() => em.GetComponentData<Health>(fresh).Value == 6);
    }

    [Fact]
    public void FullReliableWindowResumesSpawnsAndVisibilityReentry()
    {
        const int count = 1300; // 19 transforms per packet, more than one 64-packet reliable window
        using var g = new Game();
        Entity first = Entity.Null;
        uint id = 0;
        for (int i = 0; i < count; i++)
        {
            Entity e = g.Host.CreateEntity();
            g.Host.AddComponentData(e, LocalTransform.FromPosition(i, 2, 0));
            uint spawned = g.Source.Spawn(e);
            if (i == 0) (first, id) = (e, spawned);
        }
        g.Until(() => g.Source.LastPayloadBytes > 0);
        Assert.InRange(g.Source.LastPayloadBytes, 1, 64 * ReplicaPacket.Limit);
        g.Host.SetComponentData(first, LocalTransform.FromPosition(99, 0, 0));
        g.Until(() => g.Target.Count == count && g.Target.TryGetEntity(id, out Entity local) &&
            g.Local.GetComponentData<LocalTransform>(local).Position.x == 99);
        Assert.True(g.Target.TryGetEntity(id, out Entity original));
        g.Source.Interest = (_, _) => false;
        g.Until(() => g.Target.Count == 0);
        Assert.False(g.Local.Exists(original));
        g.Host.SetComponentData(first, LocalTransform.FromPosition(101, 0, 0));
        g.Source.Interest = null;
        g.Until(() => g.Target.Count == count);
        Assert.True(g.Target.TryGetEntity(id, out Entity replacement));
        Assert.NotEqual(original, replacement);
        Assert.Equal(101f, g.Local.GetComponentData<LocalTransform>(replacement).Position.x);
    }

    [Fact]
    public void SceneChangeDefersSnapshotsAndSamplingCanDrivePrediction()
    {
        using var g = new Game();
        Entity player = g.Host.CreateEntity(typeof(Health));
        uint id = g.Source.Spawn(player);
        var samples = new List<(ulong Tick, int Value)>();
        g.Target.OnSnapshot<Health>((e, tick, hp) =>
        {
            Assert.Equal(id, g.Local.GetComponentData<NetworkIdentity>(e).Id);
            samples.Add((tick, hp.Value));
        });
        g.Until(() => samples.Count == 1);
        Assert.True(g.Target.TryGetEntity(id, out Entity local));
        g.Host.SetComponentData(player, new Health { Value = 9 });
        g.Until(() => samples.Count > 1);
        Assert.Equal(9, samples[1].Value);
        Assert.True(samples[1].Tick > samples[0].Tick);
        Assert.Equal(0, g.Local.GetComponentData<Health>(local).Value);
        uint revision = 0;
        g.Client.SceneRequested += (_, next) => revision = next;
        g.Server.ChangeScene(5);
        g.Until(() => revision != 0);
        Assert.Equal(0, g.Target.Count);
        Assert.False(g.Local.Exists(local));
        Assert.Equal(0, g.Source.LastPayloadBytes);
        Assert.True(g.Client.ConfirmScene(revision));
        g.Until(() => g.Target.Count == 1);
        Assert.True(g.Target.TryGetEntity(id, out Entity recreated));
        Assert.Equal(9, g.Local.GetComponentData<Health>(recreated).Value);
    }

    [Fact]
    public void IncompatibleCodecsCannotMutateTheWorld()
    {
        var schema = new ReplicationSchema(3).RegisterTransform(11);
        Assert.Throws<ArgumentException>(() => schema.RegisterTransform(42));
        using var g = new Game(target: schema);
        Assert.Throws<InvalidOperationException>(() => schema.RegisterTransform(43));
        g.Source.Spawn(g.Host.CreateEntity(typeof(Health)));
        g.Until(() => g.Target.SchemaMismatch);
        Assert.Equal(0, g.Local.EntityCount);
    }
}
